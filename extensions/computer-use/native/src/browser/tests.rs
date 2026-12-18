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
fn browser_refs_are_bound_to_document_tab_and_safe_light_dom() -> Result<()> {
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
    assert!(doc.target(&focus, "tab-b", reference)?.is_none());
    assert!(
        doc.target(&focus, "tab-a", reference)?
            .is_some_and(|el| el.focused && el.editable)
    );
    let changed = to_raw_value(&serde_json::from_str::<Value>(
        &raw.get().replace("102", "987"),
    )?)?;
    assert!(
        dom::document(&changed)?
            .target(&focus, "tab-a", reference)?
            .is_none()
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
    for n in [20, 21] {
        let data = find(
            &json!({"nodeType":9,"nodeName":"#document","nodeId":1,"children":vec![&node;n]}),
            0,
            json!({"role":"button"}),
        )?;
        assert_eq!(data["elements"].as_array().unwrap().len(), 20);
        assert_eq!(data["scanIncomplete"], false);
        assert_eq!(data["resultsLimited"], n == 21);
    }
    assert!(find(&json!({"nodeType":9,"nodeName":"#document","nodeId":1,"documentURL":"chrome://settings"}),0,json!({"role":"text"})).is_err());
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
    let focus = to_raw_value(&json!({"nodeId":0}))?;
    assert_eq!(
        dom::document(&data)?
            .target(&focus, "fixture", reference)?
            .unwrap()
            .backend,
        7
    );
    for role in ["input", "textbox", "searchbox"] {
        assert_eq!(
            find(&root, 0, json!({"role":role}))?["elements"][0]["role"],
            "searchbox"
        );
    }
    let all = find(&root, 0, json!({"role":"button"}))?;
    assert_eq!(all["resultsLimited"], true);
    assert_eq!(all["scanIncomplete"], false);
    assert!(all["elements"].to_string().len() <= 8192);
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
            {"type":"page","id":"privileged","title":"hidden","url":"CHROME-extension://private"},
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
        json!({"tabs":[{"id":"abc-123","title":"A tab"}]})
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
