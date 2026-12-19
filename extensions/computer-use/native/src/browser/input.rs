//! Desktop-gated operations only. A reference is bound to one tab, document,
//! backend node and redacted metadata, not a selector or page-supplied URL.
use super::*;
use crate::protocol::{Window, check_text};

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Operation {
    Click,
    Focus,
    Type,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Input {
    port: NonZeroU16,
    tab: String,
    element: String,
    operation: Operation,
    text: Option<String>,
    #[serde(default)]
    verify_text: bool,
    #[serde(default)]
    content_roles: Vec<String>,
}

// This is a closed, audited predicate/action in a fresh isolated world. Never
// interpolate input into it or expose Runtime.evaluate, scripts or selectors.
// Click/focus are DOM activations on this exact node, not coordinates: hiding
// or replacing a node cannot redirect a click to the next thing underneath.
const CHECK: &str = r#"function (op, start, expected, bounds) {
 'use strict';
 // Debuggers can expose headless and background pages with the same title.
 // Also bind the OS frame, allowing for decorations and physical-pixel DPI.
 if (navigator.userAgent.includes('Headless') || ![1,devicePixelRatio].some(scale =>
     [screenX,screenY,outerWidth,outerHeight].every((v,i) => Math.abs(v*scale-bounds[i]) <= [16,48,32,64][i]))) return false;
 if (!this.isConnected || this.ownerDocument !== document || window !== top ||
     !document.hasFocus() || document.visibilityState !== 'visible' ||
     !(this instanceof HTMLElement) || !this.checkVisibility({opacityProperty:true,visibilityProperty:true})) return false;
 const box=this.getBoundingClientRect(), x=box.x+box.width/2, y=box.y+box.height/2;
 if (box.width<1 || box.height<1) return false;
 // A document-level hit only identifies the outermost shadow host. Check
 // each boundary and the inner node synchronously with the operation.
 for (let node=this;;) {
   if (node.closest('[hidden],[inert],[contenteditable]:not([contenteditable="false" i]),[aria-hidden="true" i],[aria-disabled="true" i]') ||
       node.matches(':disabled,[disabled],[readonly],[download]')) return false;
   const root=node.getRootNode();
   if (root!==document && (!(root instanceof ShadowRoot) || root.mode!=='open')) return false;
   const hit=root.elementFromPoint(x,y);
   if (!hit || !node.contains(hit)) return false;
   if (root===document) break;
   node=root.host;
 }
 if (op==='click') {
   const custom=this.matches('div,span') && this.getAttribute('role')?.trim().toLowerCase()==='button' &&
     !this.parentElement?.closest('a,button,summary,label,[role="button" i]');
   if (!custom && !this.matches('button,summary,a[href],input[type=button],input[type=checkbox],input[type=radio],input[type=submit]')) return false;
   if (this.localName==='a' && ['javascript:','data:'].includes(this.protocol)) return false;
   this.click(); return true;
 }
 if (!(this instanceof HTMLTextAreaElement || (this instanceof HTMLInputElement && ['text','search','tel','url'].includes(this.type))) ||
     /password|one-time-code|cc-csc|cc-number/i.test(this.autocomplete)) return false;
 const scope=this.getRootNode();
 if (op==='focus') {this.focus({preventScroll:true});return scope.activeElement===this;}
 if (scope.activeElement!==this) return 'unfocused';
 if (this.selectionStart===null) return false;
 if (op==='verify') return this.selectionStart===start+expected.length && this.value.slice(start,this.selectionStart)===expected;
 // Keep the identity/protection check and edit synchronous. A second CDP
 // Input.insertText command could instead hit a newly focused field.
 const pos=this.selectionStart, end=this.selectionEnd;
 if ((this.localName==='input' && expected.includes('\n')) ||
     (this.maxLength>=0 && this.value.length-end+pos+expected.length>this.maxLength)) return false;
 this.setRangeText(expected,pos,end,'end');
 this.dispatchEvent(new InputEvent('input',{inputType:'insertText',bubbles:true,composed:true,data:expected}));
 return pos;
}"#;

pub fn act(
    input: &Input,
    w: &Window,
    cancelled: &AtomicBool,
    guard: impl Fn() -> Result<()>,
) -> Result<Value> {
    let Input {
        port,
        tab,
        operation,
        element,
        text,
        verify_text,
        content_roles,
    } = input;
    ensure!(
        element.len() == 28
            && element.starts_with("dom:")
            && element[4..].bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid browser element"
    );
    if matches!(operation, Operation::Type) {
        check_text(text.as_deref().context("Missing text")?, false)?;
    } else {
        ensure!(text.is_none() && !verify_text, "Unexpected text arguments");
    }
    guard()?;
    let browser = Browser {
        address: SocketAddr::from((Ipv4Addr::LOCALHOST, port.get())),
        deadline: Instant::now() + Duration::from_secs(8),
        cancelled,
    };
    let page = browser.page(tab)?;
    let title = clean(&page.title);
    ensure!(
        !title.is_empty() && clean(&w.title).contains(&title),
        "Page does not match the foreground window"
    );
    let mut socket = browser.socket(tab)?;
    let mut seq = 0;
    let mut call = |method: &'static str, params: Value| -> Result<Box<RawValue>> {
        seq += 1;
        browser.call(
            &mut socket,
            seq,
            json!({"id":seq,"method":method,"params":params}),
        )
    };
    let value = |raw: Box<RawValue>| -> Result<Value> {
        serde_json::from_str(raw.get()).context("Invalid browser reply")
    };
    let doc = call("DOM.getDocument", json!({"depth":-1,"pierce":true}))?;
    let document = dom::document(&doc)?;
    let target = document
        .target(tab, element, content_roles)?
        .context("Browser element changed or protected. Run browser find again.")?;
    ensure!(
        target.editable != matches!(operation, Operation::Click),
        "Use a listed browser operation: click for a button or link, focus/type for a text field."
    );
    let frame = value(call("Page.getFrameTree", json!({}))?)?;
    let main = &frame["frameTree"]["frame"];
    ensure!(
        main["url"]
            .as_str()
            .is_some_and(|u| page.url.split('#').next() == Some(u))
            && main["id"].is_string(),
        "Page changed. Run browser find again."
    );
    let world = value(call(
        "Page.createIsolatedWorld",
        json!({"frameId":main["id"],"worldName":"Pi Desktop Guard"}),
    )?)?;
    let context = world["executionContextId"]
        .as_u64()
        .context("No isolated browser context")?;
    let resolved = value(call(
        "DOM.resolveNode",
        json!({"backendNodeId":target.backend,"executionContextId":context}),
    )?)?;
    let object = resolved["object"]["objectId"]
        .as_str()
        .context("Browser element gone")?;
    let check = |op: &'static str, start: u64, expected: &str| {
        json!({"objectId":object,"functionDeclaration":CHECK,"returnByValue":true,"silent":true,
        "arguments":[{"value":op},{"value":start},{"value":expected},
        {"value":[w.bounds.x,w.bounds.y,w.bounds.width,w.bounds.height]}]})
    };
    let op = match operation {
        Operation::Click => "click",
        Operation::Focus => "focus",
        Operation::Type => "type",
    };
    guard()?;
    let answer = value(
        call(
            "Runtime.callFunctionOn",
            check(op, 0, text.as_deref().unwrap_or_default()),
        )
        .context("Browser action uncertain. Observe before retrying.")?,
    )?;
    let accepted = &answer["result"]["value"];
    const DENIED: &str = "Browser element not confirmed. Check foreground page, visibility, protection and focus before retrying.";
    if let Some(text) = text {
        ensure!(
            accepted != "unfocused",
            "Focus the inspected field first with browser operation focus, using the same window, tab and element."
        );
        let start = accepted.as_u64().context(DENIED)?;
        if *verify_text {
            guard().context("Text sent but foreground changed. Observe before retrying.")?;
            let reply =
                call("Runtime.callFunctionOn", check("verify", start, text)).and_then(value);
            ensure!(
                reply.is_ok_and(|r| r["result"]["value"] == true),
                "Text sent but verification failed. Observe before retrying."
            );
        }
    } else {
        ensure!(accepted == true, DENIED);
    }
    Ok(json!({"sent":true,"verified":verify_text}))
}
