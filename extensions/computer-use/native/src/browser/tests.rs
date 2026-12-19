use super::*;
use crate::protocol::{self, Command};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::value::to_raw_value;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    thread,
};
use tungstenite::handshake::server::{Request, Response};

fn find(root: &Value, focus: u32, filter: Value) -> Result<Value> {
    let data = to_raw_value(&json!({"root":root}))?;
    dom::document(&data)?.find(
        &to_raw_value(&json!({"nodeId":focus}))?,
        "fixture",
        &serde_json::from_value(filter)?,
    )
}

#[test]
fn filters_values_and_password_labels_before_walking_text_or_shadow_roots() -> Result<()> {
    let secret = json!({"nodeType":3,"nodeName":"#text","nodeId":3,"nodeValue":"omitted"});
    let mut children = vec![];
    for (tag, attrs) in [
        (
            "input",
            json!([
                "id",
                "omitted",
                "aria-label",
                "omitted",
                "placeholder",
                "omitted",
                "type",
                "Password",
                "value",
                "omitted"
            ]),
        ),
        ("textarea", json!(["id", "entry", "value", "omitted"])),
        ("div", json!(["contenteditable", ""])),
        ("script", json!([])),
        ("HEAD", json!([])),
        ("template", json!([])),
        ("noscript", json!([])),
        ("style", json!([])),
    ] {
        children.push(
            json!({"nodeType":1,"nodeName":tag,"nodeId":children.len()+2,"attributes":attrs,
            "children":[secret],"shadowRoots":[secret],"contentDocument":secret}),
        );
    }
    children.push(json!({"nodeType":1,"nodeName":"BUTTON","localName":"button","nodeId":42,
        "attributes":["id","send","aria-label"," Send\t now ","onclick","omitted","href","omitted"],
        "shadowRoots":[{"nodeType":11,"nodeName":"#document-fragment","nodeId":43,"shadowRootType":"user-agent","children":[secret]},
                       {"nodeType":11,"nodeName":"#document-fragment","nodeId":44,"shadowRootType":"open",
                        "children":[{"nodeType":3,"nodeName":"#text","nodeId":45,"nodeValue":"  Hello\n 世界 😀 "}]}],
        "contentDocument":{"nodeType":9,"nodeName":"#document","nodeId":46,"documentURL":"https://example.invalid/omitted"}}));
    let root = json!({"nodeType":9,"nodeName":"#document","nodeId":1,"children":children});
    let data = find(&root, 42, json!({"role":"text"}))?;
    assert_eq!(
        data["elements"],
        json!([{"role":"text","name":"Hello 世界 😀"}])
    );
    let button = find(&root, 42, json!({"automationId":"send"}))?;
    assert_eq!(button["elements"][0]["name"], "Send now");
    assert_eq!(button["elements"][0]["focused"], true);
    assert!(!button.to_string().contains("omitted"));
    assert_eq!(
        find(&root, 42, json!({"role":"input"}))?["elements"],
        json!([])
    );
    assert!(find(&root, 42, json!({})).is_err());
    assert_eq!(data["truncated"], false);
    assert_eq!(clean(&"😀".repeat(90)), "😀".repeat(80));
    Ok(())
}

#[test]
fn browser_refs_are_bound_to_document_and_tab() -> Result<()> {
    let node = json!({"nodeId":2,"nodeType":1,"backendNodeId":103,"nodeName":"INPUT","localName":"input","attributes":["id","entry"]});
    let mut password = node.clone();
    password["attributes"] = json!(["aria-label", "secret", "type", "password"]);
    let mut disabled = node.clone();
    disabled["attributes"] = json!(["disabled", ""]);
    let mut shadow = node.clone();
    shadow["nodeName"] = "DIV".into();
    shadow["localName"] = "div".into();
    shadow["shadowRoots"] = json!([node]);
    let raw = to_raw_value(
        &json!({"root":{"nodeId":1,"nodeType":9,"nodeName":"#document","backendNodeId":102,"children":[node,password,disabled,shadow]}}),
    )?;
    let doc = dom::document(&raw)?;
    let focus = to_raw_value(&json!({"nodeId":2}))?;
    let tree = doc.find(
        &focus,
        "tab-a",
        &serde_json::from_value(json!({"role":"textbox"}))?,
    )?;
    let reference = tree["elements"][0]["element"].as_str().unwrap();
    assert_eq!(reference.len(), 28);
    assert_eq!(tree["elements"][0]["operations"], json!(["focus", "type"]));
    assert_eq!(tree.to_string().matches("dom:").count(), 1);
    assert!(!tree.to_string().contains("secret"));
    assert_eq!(tree["elements"][0]["focused"], true);
    assert!(doc.target("tab-b", reference, &[])?.is_none());
    assert!(
        doc.target("tab-a", reference, &[])?
            .is_some_and(|el| el.editable)
    );
    let changed = to_raw_value(&serde_json::from_str::<Value>(
        &raw.get().replace("102", "987"),
    )?)?;
    assert!(
        dom::document(&changed)?
            .target("tab-a", reference, &[])?
            .is_none()
    );
    Ok(())
}

#[test]
fn open_shadow_actions_do_not_escape_protected_hosts_or_frames() -> Result<()> {
    let button = json!({"nodeType":1,"nodeId":5,"backendNodeId":5,"nodeName":"button"});
    let shadow = json!({"nodeType":11,"nodeId":4,"nodeName":"#document-fragment","shadowRootType":"open","children":[button]});
    let host = json!({"nodeType":1,"nodeId":3,"nodeName":"div","shadowRoots":[shadow]});
    let mut doc =
        json!({"nodeType":9,"nodeId":1,"backendNodeId":2,"nodeName":"#document","children":[host]});
    let query = |root: &Value| find(root, 0, json!({"role":"button"}));
    assert_eq!(query(&doc)?["elements"][0]["operations"], json!(["click"]));
    let frame = json!({"nodeType":9,"nodeId":8,"backendNodeId":8,"nodeName":"#document","contentDocument":doc});
    assert!(!query(&frame)?.to_string().contains("dom:"));
    for attr in ["aria-disabled", "hidden", "contenteditable"] {
        let mut blocked = doc.clone();
        blocked["children"][0]["attributes"] = json!([attr, "true"]);
        assert!(!query(&blocked)?.to_string().contains("dom:"));
    }
    for mode in ["closed", "user-agent"] {
        doc["children"][0]["shadowRoots"][0]["shadowRootType"] = mode.into();
        assert!(!query(&doc)?.to_string().contains("dom:"));
    }
    Ok(())
}

#[test]
fn aria_buttons_use_safe_descendants_and_click_independently_of_tab_order() -> Result<()> {
    let button = json!({"nodeId":2,"backendNodeId":11,"nodeType":1,"nodeName":"DIV",
    "attributes":["id","apply","role","button","tabindex","0"],"children":[
        {"nodeId":3,"nodeType":1,"nodeName":"span","children":[{"nodeId":4,"nodeType":3,"nodeName":"#text","nodeValue":" Apply now "}]},
        {"nodeId":5,"nodeType":1,"nodeName":"div","attributes":["contenteditable","true","role","searchbox","aria-label","Search"],"children":[
            {"nodeId":6,"nodeType":3,"nodeName":"#text","nodeValue":"private"}]},
        {"nodeId":7,"nodeType":1,"nodeName":"span","attributes":["aria-hidden","true"],"children":[
            {"nodeId":8,"nodeType":3,"nodeName":"#text","nodeValue":"private"}]}
    ]});
    let root = json!({"nodeId":1,"nodeType":9,"nodeName":"#document","backendNodeId":10,"children":[button]});
    let query = json!({"role":"button","name":"Apply now"});
    assert_eq!(find(&root, 0, query)?["elements"], json!([]));
    let result = find(
        &root,
        0,
        json!({"role":"button","name":"Apply now","contentRoles":["button"]}),
    )?;
    let row = &result["elements"][0];
    assert_eq!(row["operations"], json!(["click"]));
    assert_eq!(row["automationId"], "apply");
    let reference = row["element"].as_str().unwrap();
    let resolve = |page: &Value| -> Result<bool> {
        let raw = to_raw_value(&json!({"root":page}))?;
        Ok(dom::document(&raw)?
            .target("fixture", reference, &["button".into()])?
            .is_some())
    };
    assert!(resolve(&root)?);
    let field = find(&root, 0, json!({"role":"searchbox"}))?;
    assert_eq!(field["elements"][0]["name"], "Search");
    assert!(field["elements"][0].get("operations").is_none());
    assert!(!field.to_string().contains("private"));
    assert!(
        !find(&root, 0, json!({"role":"text"}))?
            .to_string()
            .contains("private")
    );
    for attrs in [
        json!(["id", "apply", "role", "button"]),
        json!(["id", "apply", "role", "button", "tabindex", "-1"]),
    ] {
        let mut copy = root.clone();
        copy["children"][0]["attributes"] = attrs;
        assert!(resolve(&copy)?);
    }
    for attrs in [
        json!(["id", "apply", "role", "button", "aria-disabled", "true"]),
        json!(["id", "apply", "role", "button", "hidden", ""]),
        json!(["role", "button", "tabindex", "0", "aria-disabled", "true"]),
        json!(["role", "button", "tabindex", "0", "contenteditable", ""]),
        json!(["role", "link", "tabindex", "0"]),
    ] {
        let mut copy = root.clone();
        copy["children"][0]["attributes"] = attrs;
        assert!(!resolve(&copy)?);
        let data = find(
            &copy,
            0,
            json!({"role":"button", "contentRoles":["button"]}),
        )?;
        assert!(!data.to_string().contains("dom:"));
    }
    let mut labelled = root.clone();
    labelled["children"][0]["attributes"] =
        json!(["role", "button", "tabindex", "0", "aria-label", "Submit"]);
    assert_eq!(
        find(
            &labelled,
            0,
            json!({"name":"Submit", "contentRoles":["button"]})
        )?["elements"][0]["role"],
        "button"
    );
    assert_eq!(
        find(
            &labelled,
            0,
            json!({"name":"Apply now", "contentRoles":["button"]})
        )?["elements"],
        json!([])
    );
    Ok(())
}

#[test]
fn truncation_limits_depth_and_rows_but_not_shallow_siblings() -> Result<()> {
    let prefix = r#"{"nodeType":1,"nodeName":"div","nodeId":1,"children":["#;
    let leaf = r#"{"nodeType":1,"nodeName":"button","nodeId":7}"#;
    // Deeper than serde_json's default recursion limit. Parse one level at
    // a time, without relaxing the limit on parsing the rest of the protocol.
    let text = format!(
        "{{\"root\":{prefix}{}{leaf}{},{leaf}]}}}}",
        prefix.repeat(256),
        "]}".repeat(256)
    );
    let doc = RawValue::from_string(text)?;
    let data = dom::document(&doc)?.find(
        &to_raw_value(&json!({"nodeId":0}))?,
        "fixture",
        &serde_json::from_value(json!({"role":"button"}))?,
    )?;
    assert_eq!(data["elements"].as_array().unwrap().len(), 1);
    assert_eq!(data["scanIncomplete"], true);
    assert_eq!(data["truncated"], true);
    let node: Value = serde_json::from_str(leaf)?;
    for n in [21, 50, 51] {
        let data = find(
            &json!({"nodeType":9,"nodeName":"#document","nodeId":1,"children":vec![&node;n]}),
            0,
            json!({"role":"button","limit":50}),
        )?;
        assert_eq!(data["elements"].as_array().unwrap().len(), n.min(50));
        assert_eq!(data["scanIncomplete"], false);
        assert_eq!(data["resultsLimited"], n > 50);
    }
    Ok(())
}

#[test]
fn page_scheme_does_not_change_query_or_redaction() -> Result<()> {
    let mut root = json!({"nodeType":9,"nodeName":"#document","nodeId":1,"backendNodeId":1,"children":[
        {"nodeType":1,"nodeName":"button","nodeId":2,"backendNodeId":2,"attributes":["aria-label","Settings"]},
        {"nodeType":1,"nodeName":"input","nodeId":3,"backendNodeId":3,"attributes":["type","password","aria-label","private"]}
    ]});
    let query = json!({"role":"button"});
    let expected = find(&root, 0, query.clone())?;
    assert_eq!(expected["elements"][0]["operations"], json!(["click"]));
    for url in [
        "https://example.invalid/",
        "chrome://settings/",
        "chrome://newtab/",
        "edge://settings/",
        "about:blank",
    ] {
        root["documentURL"] = url.into();
        assert_eq!(find(&root, 0, query.clone())?, expected);
        assert_eq!(
            find(&root, 0, json!({"name":"private"}))?["elements"],
            json!([])
        );
    }
    Ok(())
}

#[test]
fn clipped_names_and_text_are_not_exact_matches() -> Result<()> {
    let prefix = "😀".repeat(80);
    let long = format!("{prefix}!");
    let root = json!({"nodeType":9,"nodeName":"#document","nodeId":1,"children":[
        {"nodeId":2,"nodeType":1,"nodeName":"button","children":[
            {"nodeId":3,"nodeType":1,"nodeName":"span","children":[{"nodeId":4,"nodeName":"#text","nodeType":3,"nodeValue":long}]}]},
        {"nodeId":5,"nodeType":1,"nodeName":"button","attributes":["aria-label",long]}
    ]});
    for role in ["button", "text"] {
        let rows = find(&root, 0, json!({"role":role}))?;
        assert_eq!(
            rows["elements"].as_array().unwrap().len(),
            if role == "button" { 2 } else { 1 }
        );
        for item in rows["elements"].as_array().unwrap() {
            assert_eq!(item["name"], prefix);
            assert_eq!(item["textTruncated"], true);
        }
        assert_eq!(
            find(&root, 0, json!({"role":role, "name":prefix}))?["elements"],
            json!([])
        );
    }
    Ok(())
}

#[test]
fn match_and_revalidate_after_repeated_templates() -> Result<()> {
    let mut children = vec![
        json!({"nodeId":3,"nodeType":1,"nodeName":"button","attributes":["aria-label","模".repeat(160)]});
        350
    ];
    children.push(json!({"nodeId":4,"nodeType":1,"backendNodeId":7,"nodeName":"button","attributes":["id","late"],"children":[
        {"nodeId":5,"nodeType":1,"nodeName":"span","children":[{"nodeId":6,"nodeName":"#text","nodeType":3,"nodeValue":"确定"}]},
        {"nodeId":7,"nodeType":1,"nodeName":"span","attributes":["hidden",""],"children":[{"nodeId":8,"nodeName":"#text","nodeType":3,"nodeValue":"secret"}]}
    ]}));
    children
        .push(json!({"nodeId":9,"nodeType":1,"nodeName":"input","attributes":["type","search"]}));
    let root = json!({"nodeType":9,"nodeName":"#document","nodeId":1,"backendNodeId":1,"children":children});
    let result = find(&root, 0, json!({"name":"确定","automationId":"late"}))?;
    assert_eq!(result["truncated"], false);
    let reference = result["elements"][0]["element"].as_str().unwrap();
    let data = to_raw_value(&json!({"root":root}))?;
    assert_eq!(
        dom::document(&data)?
            .target("fixture", reference, &[])?
            .unwrap()
            .backend,
        7
    );
    assert_eq!(
        find(&root, 0, json!({"role":"textbox"}))?["elements"],
        json!([])
    );
    assert_eq!(
        find(&root, 0, json!({"role":"textbox","roleAlias":"searchbox"}))?["elements"][0]["role"],
        "searchbox"
    );
    for role in ["input", "searchbox"] {
        assert_eq!(
            find(&root, 0, json!({"role":role}))?["elements"][0]["role"],
            "searchbox"
        );
    }
    let all = find(&root, 0, json!({"role":"button"}))?;
    assert_eq!(all["resultsLimited"], true);
    assert_eq!(all["scanIncomplete"], false);
    assert!(all["elements"].to_string().len() <= 32 * 1024);
    Ok(())
}

#[test]
fn paging_counts_matches_and_never_skips_a_row_at_the_byte_boundary() -> Result<()> {
    let mut children = Vec::new();
    for i in 0..240 {
        children.push(json!({"nodeType":1,"nodeName":"hr","nodeId":1000+i}));
        let href = format!(
            "https://example.invalid/{i}/{}",
            "x".repeat(if i % 16 == 0 { 3000 } else { 110 })
        );
        children.push(json!({"nodeType":1,"nodeName":"a","nodeId":2+i,"backendNodeId":2+i,"attributes":["href",href,"id",i.to_string()]}));
    }
    let doc = json!({"nodeType":9,"nodeName":"#document","nodeId":1,"backendNodeId":1,"children":children});
    let mut offset = 0;
    loop {
        let page = find(&doc, 0, json!({"role":"link","limit":200,"offset":offset}))?;
        let rows = page["elements"].as_array().unwrap();
        assert!(!rows.is_empty() && rows.len() < 200);
        assert!(serde_json::to_vec(rows)?.len() <= 32 * 1024);
        for row in rows {
            assert_eq!(row["automationId"], offset.to_string());
            assert!(row["href"].is_string());
            offset += 1;
        }
        if page["resultsLimited"] == false {
            break;
        }
    }
    assert_eq!(offset, 240);
    assert_eq!(
        find(&doc, 0, json!({"role":"link","offset":240}))?["elements"],
        json!([])
    );
    for invalid in [
        json!({"role":"link","limit":0}),
        json!({"role":"link","limit":201}),
        json!({"offset":4}),
    ] {
        assert!(find(&doc, 0, invalid).is_err());
    }
    Ok(())
}

#[test]
fn containers_match_bare_tags_and_arbitrary_roles_without_granting_actions() -> Result<()> {
    let doc = json!({"nodeType":9,"nodeName":"#document","nodeId":1,"backendNodeId":1,"baseURL":"https://example.invalid/path/","children":[
        {"nodeType":1,"nodeName":"article","nodeId":2,"backendNodeId":2,"children":[
            {"nodeType":1,"nodeName":"div","nodeId":3,"backendNodeId":3,"attributes":["role","custom-panel"],"children":[
                {"nodeType":3,"nodeName":"#text","nodeId":4,"nodeValue":"First"},
                {"nodeType":1,"nodeName":"a","nodeId":5,"backendNodeId":5,"attributes":["href","../more?id=7#intro"],"children":[
                    {"nodeType":3,"nodeName":"#text","nodeId":6,"nodeValue":"More"}]},
                {"nodeType":1,"nodeName":"div","nodeId":7,"attributes":["contenteditable","true"],"children":[
                    {"nodeType":3,"nodeName":"#text","nodeId":8,"nodeValue":"omitted"}]}]},
            {"nodeType":1,"nodeName":"textarea","nodeId":9,"children":[{"nodeType":3,"nodeName":"#text","nodeId":10,"nodeValue":"omitted"}]}]},
        {"nodeType":1,"nodeName":"div","nodeId":11,"backendNodeId":11,"attributes":["role","article"],"children":[
            {"nodeType":1,"nodeName":"a","nodeId":12,"backendNodeId":12,"attributes":["href","/other"],"children":[
                {"nodeType":3,"nodeName":"#text","nodeId":13,"nodeValue":"Second"}]}]}
    ]});
    let articles = find(&doc, 0, json!({"role":"article","previewChars":512}))?;
    let rows = articles["elements"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["text"], "First More");
    assert_eq!(rows[1]["text"], "Second");
    assert_eq!(rows[0]["operations"], json!(["read"]));
    let scope = rows[0]["element"].as_str().unwrap();
    let scoped = |role: &str| {
        find(
            &doc,
            0,
            json!({"role":role,"within":scope,"previewChars":512}),
        )
    };
    assert_eq!(scoped("CUSTOM-panel")?["elements"][0]["text"], "First More");
    let divs = scoped("div")?;
    let divs = divs["elements"].as_array().unwrap();
    assert_eq!(divs.len(), 2);
    assert_eq!(divs[0], json!({"tag":"div","role":"div"})); // editable: metadata only
    assert_eq!(divs[1]["role"], "custom-panel");
    let links = scoped("link")?;
    assert_eq!(links["elements"].as_array().unwrap().len(), 1);
    assert_eq!(
        links["elements"][0]["href"],
        "https://example.invalid/more?id=7#intro"
    );
    let read = json!({"within":scope,"role":"text","roleAlias":"link","chunkText":true});
    let data = find(&doc, 0, read.clone())?;
    assert_eq!(data["elements"].as_array().unwrap().len(), 3);
    assert!(!data.to_string().contains("omitted"));
    let raw = to_raw_value(&json!({"root":doc}))?;
    let tree = dom::document(&raw)?;
    assert!(tree.target("fixture", scope, &[])?.is_none());
    assert!(
        tree.find(
            &to_raw_value(&json!({"nodeId":0}))?,
            "other",
            &serde_json::from_value(read.clone())?
        )
        .is_err()
    );
    let mut changed = doc.clone();
    changed["children"][0]["backendNodeId"] = 200.into();
    assert!(find(&changed, 0, read).is_err());
    Ok(())
}

#[test]
fn link_destinations_preserve_url_components_and_bind_clicks() -> Result<()> {
    let page = |href: &str| {
        json!({"nodeType":9,"nodeName":"#document","nodeId":1,"backendNodeId":1,"children":[
        {"nodeType":1,"nodeName":"a","nodeId":2,"backendNodeId":2,"attributes":["href",href,"aria-label","Go"]}]})
    };
    let query = |href: &str| find(&page(href), 0, json!({"role":"link"}));
    let href = "https://user:fixture@example.invalid/product?id=123&code=CN&%74oken=a%2Bb#view?tab=details";
    let result = query(href)?;
    let row = &result["elements"][0];
    assert_eq!(row["href"], href);
    assert!(row.get("hrefRedacted").is_none());
    let reference = row["element"].as_str().unwrap();
    for address in [
        href.to_owned(),
        href.replace("CN", "US"),
        href.replace("details", "reviews"),
    ] {
        let raw = to_raw_value(&json!({"root":page(&address)}))?;
        let target = dom::document(&raw)?.target("fixture", reference, &[])?;
        assert_eq!(target.is_some(), address == href);
    }
    for url in ["data:text/plain,omitted", "javascript:omitted()"] {
        assert!(!query(url)?.to_string().contains("omitted"));
    }
    Ok(())
}

fn accept(listener: &TcpListener) -> TcpStream {
    let (stream, addr) = listener.accept().unwrap();
    assert!(addr.ip().is_loopback());
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
}
fn discovery(listener: &TcpListener, pages: &Value) {
    let mut stream = accept(listener);
    let mut lines = BufReader::new(&stream).lines();
    assert_eq!(lines.next().unwrap().unwrap(), "GET /json/list HTTP/1.1");
    assert!(lines.any(|line| line.unwrap().is_empty()));
    let text = pages.to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{text}",
        text.len()
    )
    .unwrap();
}
fn debugger(listener: &TcpListener) -> WebSocket<TcpStream> {
    tungstenite::accept_hdr(accept(listener), |req: &Request, res: Response| {
        assert_eq!(req.uri().to_string(), "/devtools/page/abc-123");
        Ok(res)
    })
    .unwrap()
}
fn next(socket: &mut WebSocket<TcpStream>) -> Value {
    serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap()
}
#[test]
fn browser_only_pi1_uses_fixed_methods_and_never_follows_advertised_urls() -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let mock = thread::spawn(move || {
        let pages = json!([
            {"type":"worker","id":"worker","title":"hidden","url":"https://example.invalid"},
            {"type":"page","id":"extension","title":"Extension","url":"CHROME-extension://private"},
            {"type":"page","id":"newtab","title":"New tab","url":"chrome://newtab/"},
            {"type":"page","id":"../bad","title":"hidden","url":"about:blank"},
            {"type":"page","id":"abc-123","title":"  A   tab ","url":"https://example.invalid/hidden",
             "webSocketDebuggerUrl":"ws://example.invalid/not-used"}
        ]);
        discovery(&listener, &pages);
        discovery(&listener, &pages);
        let mut socket = debugger(&listener);
        assert_eq!(
            next(&mut socket),
            json!({"id":1,"method":"DOM.getDocument","params":{"depth":-1,"pierce":true}})
        );
        socket
            .send(Message::text(r#"{"method":"DOM.documentUpdated"}"#))
            .unwrap();
        socket
            .send(Message::text(
                json!({"id":1,"result":{"root":{"nodeId":77,"nodeName":"button","nodeType":1}}})
                    .to_string(),
            ))
            .unwrap();
        assert_eq!(
            next(&mut socket),
            json!({"id":2,"method":"DOM.querySelector","params":{"nodeId":77,"selector":":focus"}})
        );
        socket
            .send(Message::text(r#"{"id":2,"result":{"nodeId":77}}"#))
            .unwrap();
        assert!(matches!(socket.read(), Ok(Message::Close(_))));
        discovery(&listener, &pages);
        let mut rejected = debugger(&listener);
        next(&mut rejected);
        rejected
            .send(Message::text(r#"{"id":1,"error":{"message":"hidden"}}"#))
            .unwrap();
    });
    let line = |v: Value| format!("{}\n", STANDARD.encode(v.to_string()));
    let tabs = line(json!({"action":"tabs","port":port,"remote":true}));
    let query = line(
        json!({"action":"browserFind","port":port,"tab":"abc-123","control":{"role":"button"}}),
    );
    let mut out = Vec::new();
    let dispatch = |req| match req {
        Command::Browser(query) => execute(query, &AtomicBool::new(false)),
        _ => panic!("browser request touched the desktop"),
    };
    protocol::run(tabs.as_bytes(), &mut out, false, dispatch)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&out)?,
        json!({"tabs":[{"id":"extension","title":"Extension"},{"id":"newtab","title":"New tab"},{"id":"abc-123","title":"A tab"}]})
    );
    out.clear();
    protocol::run(query.repeat(2).as_bytes(), &mut out, true, dispatch)?;
    let result = String::from_utf8(out)?;
    assert!(result.contains("\"focused\":true") && result.contains("!Cannot read browser"));
    assert!(!result.contains("hidden"));
    mock.join().unwrap();
    Ok(())
}

#[test]
fn invalid_identifiers_ports_and_cancelled_requests_do_not_connect() {
    for id in [
        "",
        "../id",
        "x?query",
        "a\r\nb",
        "example.invalid",
        &"x".repeat(129),
    ] {
        assert!(!valid_id(id));
    }
    for value in [
        json!({"action":"tabs","port":0}),
        json!({"action":"dom","port":9222,"tab":"page"}),
        json!({"action":"browserFind","port":65536,"tab":"page","control":{"name":"Go"}}),
        json!({"action":"browserFind","port":123,"tab":"page"}),
        json!({"action":"browserFind","port":123,"control":{"name":"Go"}}),
        json!({"action":"evaluate","port":123}),
    ] {
        assert!(serde_json::from_value::<Command>(value).is_err());
    }
    let error = execute(
        Query::Tabs {
            port: NonZeroU16::MIN,
        },
        &AtomicBool::new(true),
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "Browser request cancelled");
}
