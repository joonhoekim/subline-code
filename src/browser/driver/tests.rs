use super::{super::Wait, *};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
};

type Pages = &'static [(&'static str, &'static str)];

/// A server for one test. A body that starts with `HTTP/` is the whole answer.
struct Site {
    port: u16,
}

impl Site {
    fn start(pages: Pages) -> Self {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        thread::spawn(move || {
            for client in server.incoming().flatten() {
                thread::spawn(move || Self::answer(client, pages, port));
            }
        });
        Self { port }
    }

    fn answer(mut client: TcpStream, pages: Pages, port: u16) -> Option<()> {
        // Chrome may connect ahead without sending a request.
        client
            .set_read_timeout(Some(Duration::from_secs(20)))
            .ok()?;
        let mut request = [0; 8192];
        let n = client.read(&mut request).ok()?;
        let request = String::from_utf8_lossy(&request[..n]).into_owned();
        let path = request.split(' ').nth(1)?.split('?').next()?.to_owned();
        if path == "/slow" {
            thread::sleep(Duration::from_millis(700));
        }
        let page = pages.iter().find(|(p, _)| *p == path).map(|p| p.1);
        let answer = match page {
            Some(whole) if whole.starts_with("HTTP/") => whole.replace('\n', "\r\n"),
            Some(body) => format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<!doctype html><link rel=icon href='data:,'>{}",
                body.replace("PORT", &port.to_string())
            ),
            None => "HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 4\r\n\r\ngone"
                .into(),
        };
        client.write_all(answer.as_bytes()).ok()
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn open(&self, path: &str) -> Browser {
        Browser::launch(&self.url(path), &env::temp_dir(), true, true).unwrap()
    }
}

impl Browser {
    fn view(&mut self, interactive: bool) -> String {
        self.snapshot(None, interactive, None, false)
            .unwrap()
            .page
            .unwrap()
    }

    fn text(&mut self, target: &str) -> String {
        let look = Look::Text(Some(target.into()));
        self.look(&look).unwrap().page.unwrap()
    }

    fn until(&mut self, wait: Wait) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let (done, state) = self.reached(&wait).unwrap();
            if done {
                return;
            }
            assert!(Instant::now() < deadline, "{wait:?}: {state}");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The reference on the line with this text.
fn at(view: &str, text: &str) -> String {
    let line = view
        .lines()
        .find(|l| l.contains(text))
        .unwrap_or_else(|| panic!("no {text} in\n{view}"));
    let start = line.find("@e").unwrap_or_else(|| panic!("{line}"));
    line[start..].split(' ').next().unwrap().to_owned()
}

fn failure<T>(result: Result<T>) -> String {
    match result {
        Ok(_) => panic!("expected a refusal"),
        Err(e) => format!("{e:#}"),
    }
}

#[test]
fn checks_browser_policy_before_launch() {
    let launch = |url, local| Browser::launch(url, &env::temp_dir(), true, local);
    assert!(launch("https://example.org/", true).is_err());
    assert!(launch("http://user:secret@localhost/", false).is_err());
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn headless_tab_stays_bound_to_its_target() -> Result<()> {
    let site = Site::start(&[
        (
            "/",
            "HTTP/1.1 302 Found\nLocation: /form\nConnection: close\n\n",
        ),
        (
            "/form",
            r#"<input id="name" oninput="this.dataset.edited=event.isTrusted">
<button onclick="const n=document.getElementById('name'); if(event.isTrusted && n.dataset.edited==='true' && n.value===&quot;O'Reilly &lt;script&gt;&quot;) location.hash='clicked'">Submit</button>"#,
        ),
    ]);
    let mut tab = site.open("/");
    let profile = tab._profile.path().to_owned();
    assert!(tab.alive() && tab.tab_open());
    assert_eq!(tab.url()?, site.url("/form"));
    tab.fill("#name", "O'Reilly <script>")?;
    assert!(tab.click("button'", "left", 1).is_err());
    let said = tab.click("button", "left", 1)?;
    assert!(said.contains("#clicked"), "{said}");
    assert_eq!(tab.url()?, site.url("/form#clicked"));
    tab.show()?;
    assert!(tab.screenshot(None, false)?.starts_with(b"\x89PNG"));

    let deadline = Instant::now() + ACTION;
    tab.page(
        "Page.navigate",
        json!({"url":"data:text/html,<input>"}),
        deadline,
    )?;
    assert!(tab.url().is_err());
    assert!(tab.fill("input", "private").is_err());
    assert!(tab.click("input", "left", 1).is_err());
    assert!(tab.screenshot(None, false).is_err());
    assert!(tab.snapshot(None, false, None, false).is_err());
    assert!(tab.look(&Look::Text(None)).is_err());
    assert!(tab.reached(&Wait::Text("x".into(), true)).is_err());

    tab.create(deadline)?;
    let target = tab.target.clone();
    tab.whole("Target.closeTarget", json!({"targetId": target}), deadline)?;
    while tab.tab_open() {
        ensure!(Instant::now() < deadline, "closed target still open");
        thread::sleep(Duration::from_millis(10));
    }
    // Another tab never takes its place unasked.
    assert!(tab.alive());
    assert!(tab.show().is_err());
    assert!(failure(tab.url()).contains("slc browser tab N"));
    drop(tab);
    assert!(!profile.exists());
    Ok(())
}

const CONTROLS: Pages = &[(
    "/",
    r#"<title>Controls</title><main><h1>Order</h1><p>Two <b>bold</b> words</p>
<label>Name <input id=name value=Ada required></label>
<label>Secret <input id=pw type=password></label>
<label>Day <input id=day type=date></label>
<label><input type=checkbox id=agree> Agree</label>
<label>Size <select id=size onchange="this.dataset.saw=this.value"><option value=s>Small<option value=l>Large<option disabled>Huge</select></label>
<button id=off disabled>Off</button>
<div id=card style="cursor:pointer" onclick="document.title='card'"><span>Open card</span></div>
<div id=note contenteditable>old</div>
<ul><li>One<li>Two</ul>
<button onclick="document.getElementById('log').textContent+=event.detail+(event.button?'r':'l')" oncontextmenu="document.getElementById('log').textContent+='menu';return false">Count</button>
<p id=log></p><input id=keys onkeydown="this.dataset.last=event.key+(event.ctrlKey?'+c':'')">
<script>document.getElementById('name').addEventListener('input',e=>{if(!e.isTrusted)document.title='untrusted'})</script></main>"#,
)];

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn a_snapshot_reads_and_its_references_work() -> Result<()> {
    let site = Site::start(CONTROLS);
    let mut tab = site.open("/");
    let view = tab.view(false);
    for line in [
        "heading \"Order\" level 1",
        "text \"Two bold words\"",
        "textbox \"Name\" required = \"Ada\"",
        "checkbox \"Agree\" not checked",
        "button \"Off\" disabled",
        "clickable \"Open card\"",
        "editable = \"old\"",
        "listitem",
        "text \"One\"",
    ] {
        assert!(view.contains(line), "{line} in\n{view}");
    }
    assert_eq!(view.matches("Agree").count(), 1, "{view}");
    assert!(!view.contains("text \"old\""), "{view}");
    // What it holds is not its name, so writing keeps the reference.
    let note = at(&view, "editable");
    tab.fill(&note, "new")?;
    tab.type_text(Some(&note), "er")?;
    assert_eq!(tab.text(&note), "newer");
    let few = tab.view(true);
    assert!(!few.contains("Order") && !few.contains("bold"), "{few}");
    // The same element keeps its number.
    let name = at(&view, "\"Name\"");
    assert_eq!(name, at(&few, "\"Name\""));

    tab.fill(&name, "Grace")?;
    let value = |tab: &mut Browser, t: &str| tab.look(&Look::Value(t.into())).unwrap();
    assert_eq!(value(&mut tab, "#name").page.unwrap(), "Grace");
    tab.fill("#name", "")?;
    assert_eq!(value(&mut tab, "#name").page.unwrap(), "");
    tab.type_text(Some(&name), "Añ한 !")?;
    assert_eq!(value(&mut tab, "#name").page.unwrap(), "Añ한 !");
    tab.type_text(None, "x")?;
    assert_eq!(value(&mut tab, "#name").page.unwrap(), "Añ한 !x");
    tab.press("Control+a", None)?;
    tab.press("Backspace", None)?;
    assert_eq!(value(&mut tab, "#name").page.unwrap(), "");

    tab.fill("#pw", "hunter22")?;
    let hidden = value(&mut tab, "#pw");
    assert!(hidden.page.is_none() && hidden.said.contains("8 characters"));
    assert!(!tab.view(false).contains("hunter22"));

    tab.fill("#day", "2030-01-31")?;
    assert_eq!(value(&mut tab, "#day").page.unwrap(), "2030-01-31");
    assert!(failure(tab.fill("#day", "soon")).contains("2030-01-31"));

    tab.fill("#note", "new")?;
    assert_eq!(tab.text("#note").trim(), "new");

    let agree = at(&view, "Agree");
    tab.check(&agree, true)?;
    assert!(tab.check(&agree, true)?.contains("already"));
    let view_now = tab.view(false);
    let line = view_now.lines().find(|l| l.contains("Agree")).unwrap();
    assert!(
        line.contains(" checked") && !line.contains("not checked"),
        "{line}"
    );
    tab.check(&agree, false)?;
    assert!(failure(tab.fill(&agree, "yes")).contains("check"));

    assert!(
        tab.select("#size", &["Large".into()])?
            .contains("\"Large\"")
    );
    assert_eq!(value(&mut tab, "#size").page.unwrap(), "l");
    let saw = Look::Attribute("#size".into(), "data-saw".into());
    assert_eq!(tab.look(&saw)?.page.unwrap(), "l");
    let none = failure(tab.select("#size", &["Medium".into()]));
    assert!(
        none.contains("\"Small\", \"Large\"") && !none.contains("Huge"),
        "{none}"
    );

    assert!(failure(tab.click("#off", "left", 1)).contains("is disabled"));
    tab.click("text=x, #card", "left", 1).unwrap_err();
    tab.click(&at(&view, "Open card"), "left", 1)?;
    assert_eq!(tab.look(&Look::Title)?.page.unwrap(), "card");

    let count = at(&view, "Count");
    tab.click(&count, "left", 2)?;
    tab.click(&count, "right", 1)?;
    assert_eq!(tab.text("#log"), "1l2lmenu");
    tab.press("Control+k", Some("#keys"))?;
    let last = Look::Attribute("#keys".into(), "data-last".into());
    assert_eq!(tab.look(&last)?.page.unwrap(), "k+c");

    let part = tab.snapshot(Some("ul"), false, None, false)?.page.unwrap();
    assert!(part.contains("One") && !part.contains("Name"), "{part}");
    let shallow = tab.snapshot(None, false, Some(1), false)?;
    assert!(shallow.said.contains("--depth"), "{}", shallow.said);
    assert!(!shallow.page.unwrap().contains("One"));
    Ok(())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn a_reference_never_means_another_element() -> Result<()> {
    let site = Site::start(&[
        (
            "/",
            r#"<button id=a onclick="hit('a')">Delete A</button><button id=b onclick="hit('b')">Keep</button>
<p id=log></p><script>const hit=x=>document.getElementById('log').textContent+=x</script>"#,
        ),
        ("/next", "<button>Delete A</button><p id=log></p>"),
    ]);
    let mut tab = site.open("/");
    let view = tab.view(true);
    let (a, b) = (at(&view, "Delete A"), at(&view, "Keep"));
    let run = |tab: &mut Browser, code: &str| {
        let deadline = Instant::now() + ACTION;
        tab.page("Runtime.evaluate", json!({"expression": code}), deadline)
            .unwrap();
    };
    // Reused for another row, as lists do.
    run(&mut tab, "a.textContent='Delete B'");
    let refused = failure(tab.click(&a, "left", 1));
    assert!(
        refused.contains("is now button \"Delete B\"") && refused.contains("new snapshot"),
        "{refused}"
    );
    // Replaced by one that looks the same.
    run(&mut tab, "b.outerHTML=b.outerHTML");
    let refused = failure(tab.click(&b, "left", 1));
    assert!(refused.contains("no longer on the page"), "{refused}");
    let again = tab.view(true);
    assert_eq!(at(&again, "Delete B"), a);
    assert_ne!(at(&again, "Keep"), b);
    assert!(failure(tab.click("@e999", "left", 1)).contains("not from a snapshot"));
    assert_eq!(tab.text("#log"), "");

    tab.open(&site.url("/next"))?;
    let refused = failure(tab.click(&a, "left", 1));
    assert!(refused.contains("new snapshot"), "{refused}");
    let view = tab.view(true);
    assert_ne!(at(&view, "Delete A"), a);
    assert!(failure(tab.click(&a, "left", 1)).contains("page that is gone"));
    // Going back does not bring an old number to life for something else.
    tab.travel(-1)?;
    assert!(tab.click(&a, "left", 1).is_err());

    // Another tab has numbers of its own.
    let here = at(&tab.view(true), "Keep");
    tab.new_tab(&site.url("/next"))?;
    let refused = failure(tab.click(&here, "left", 1));
    assert!(refused.contains("belongs to tab 1"), "{refused}");
    Ok(())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn a_refused_click_says_what_was_there() -> Result<()> {
    let site = Site::start(&[(
        "/",
        r#"<style>#cover{position:fixed;inset:0;background:#fff8}</style>
<button id=save onclick="document.title='saved'">Save changes</button><button id=run onmouseenter="this.style.marginLeft='600px'" onclick="document.title='ran'">Run</button>
<button id=gone style="display:none">Hidden</button><div id=cover aria-label="Cookie notice" onclick="document.title='cover'"></div>"#,
    )]);
    let mut tab = site.open("/");
    let refused = failure(tab.click("#save", "left", 1));
    assert!(
        refused.contains("covered by div#cover \"Cookie notice\""),
        "{refused}"
    );
    let missing = failure(tab.click("#save-button", "left", 1));
    assert!(
        missing.contains("Similar") && missing.contains("button \"Save changes\""),
        "{missing}"
    );
    assert!(failure(tab.click("#gone", "left", 1)).contains("not displayed"));
    assert!(failure(tab.click("a[", "left", 1)).contains("not a CSS selector"));
    let deadline = Instant::now() + ACTION;
    tab.page(
        "Runtime.evaluate",
        json!({"expression": "cover.remove()"}),
        deadline,
    )?;
    // It jumps away as the pointer arrives.
    let refused = failure(tab.click("#run", "left", 1));
    assert!(refused.contains("nothing was clicked"), "{refused}");
    assert_eq!(tab.look(&Look::Title)?.page.unwrap(), "");
    tab.click("#save", "left", 1)?;
    assert_eq!(tab.look(&Look::Title)?.page.unwrap(), "saved");
    Ok(())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn a_page_may_navigate_while_it_is_clicked() -> Result<()> {
    let site = Site::start(&[
        (
            "/",
            r#"<title>First</title><button id=down onmousedown="location.href='/second'">Down</button>
<button id=up onclick="location.href='/slow'">Up</button>
<button id=hover onmouseover="location.href='/second'" onclick="fetch('/clicked')">Hover</button>
<form action="/second"><input id=q name=q></form>"#,
        ),
        (
            "/second",
            "<title>Second</title><button id=down onclick=\"document.title='wrong'\">Down</button>",
        ),
        ("/slow", "<title>Slow</title><p>arrived"),
    ]);
    let mut tab = site.open("/");
    let button = at(&tab.view(true), "\"Down\"");
    let said = tab.click(&button, "left", 1)?;
    assert!(
        said.contains("Now at") && said.contains("\"Second\"") && said.contains("are gone"),
        "{said}"
    );
    assert_eq!(tab.look(&Look::Title)?.page.unwrap(), "Second");
    assert!(tab.click(&button, "left", 1).is_err());
    tab.travel(-1)?;
    let said = tab.click("#up", "left", 1)?;
    assert!(said.contains("\"Slow\""), "{said}");
    tab.travel(-1)?;
    // Either the click is refused or it reports the new page. It never lands there.
    match tab.click("#hover", "left", 1) {
        Ok(said) => assert!(said.contains("Second"), "{said}"),
        Err(e) => assert!(format!("{e:#}").contains("othing was"), "{e:#}"),
    }
    tab.until(Wait::Url("/second".into()));
    tab.until(Wait::Idle);
    assert_eq!(tab.look(&Look::Title)?.page.unwrap(), "Second");
    tab.travel(-1)?;
    let said = tab.type_text(Some("#q"), "a\nbc")?;
    assert!(
        said.contains("Typed 2 of 4") && said.contains("q=a"),
        "{said}"
    );
    Ok(())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn frames_and_shadow_roots_are_part_of_the_page() -> Result<()> {
    // localhost and 127.0.0.1 are different sites, so that frame runs in another process.
    let site = Site::start(&[
        (
            "/",
            r#"<p style="height:900px">Tall</p><iframe id=same src="/inner?same" style="border:7px solid;padding:5px;transform:scale(.8)" width=400 height=200 title=Same></iframe>
<iframe id=other src="http://localhost:PORT/inner?other" width=400 height=200 title=Other></iframe>
<x-open></x-open><x-closed>Closed <b>label</b></x-closed><p id=log></p>
<script>const log=s=>document.getElementById('log').textContent+=s;
customElements.define('x-open',class extends HTMLElement{connectedCallback(){this.attachShadow({mode:'open'}).innerHTML='<button id=deep>Open root</button><input aria-label=Inside>';this.shadowRoot.querySelector('button').onclick=()=>log('open')}});
customElements.define('x-closed',class extends HTMLElement{constructor(){super();const r=this.attachShadow({mode:'closed'});r.innerHTML='<button><slot></slot></button>';r.querySelector('button').onclick=()=>log('closed')}});
</script>"#,
        ),
        (
            "/inner",
            r#"<button onclick="this.textContent='Done '+location.search">Press</button><input id=field aria-label=Field><select id=pick><option>A<option>B</select><p id=words>framed words</p><script>console.log('from '+location.search)</script>"#,
        ),
    ]);
    let mut tab = site.open("/");
    tab.until(Wait::Idle);
    let view = tab.view(false);
    let (same, other) = view.split_once("iframe \"Other\"").expect(&view);
    let same = same
        .split_once("iframe \"Same\"")
        .expect(&view)
        .1
        .to_owned();
    let (near, far) = (at(&same, "\"Press\""), at(other, "\"Press\""));
    let sessions: std::collections::HashSet<_> = tab
        .frames(Instant::now() + ACTION)?
        .into_iter()
        .map(|f| f.session)
        .collect();
    assert_eq!(sessions.len(), 2, "expected a frame in another process");
    tab.click(&near, "left", 1)?;
    tab.click(&far, "left", 1)?;
    let view = tab.view(false);
    assert!(
        view.contains("Done ?same") && view.contains("Done ?other"),
        "{view}"
    );
    let field = at(other, "\"Field\"");
    tab.fill(&field, "far")?;
    tab.type_text(Some(&field), " away")?;
    assert_eq!(
        tab.look(&Look::Value(field.clone()))?.page.unwrap(),
        "far away"
    );
    tab.select(&at(other, "combobox"), &["B".into()])?;
    assert!(
        tab.look(&Look::Text(None))?
            .page
            .unwrap()
            .contains("framed words")
    );
    let first = tab.scroll(Some("#words"), None)?;
    assert!(first.contains("in the frame"), "{first}");
    tab.until(Wait::Text("Done ?other".into(), true));

    tab.click(&at(&view, "Open root"), "left", 1)?;
    tab.click("#deep", "left", 1)?;
    tab.click(&at(&view, "Closed label"), "left", 1)?;
    assert_eq!(tab.text("#log"), "openopenclosed");
    tab.fill("input[aria-label=Inside]", "in")?;
    assert!(tab.text("x-open").contains("Open root"));

    let logged = tab.console(false, 0, 50, false)?;
    let all: String = logged.lines.iter().map(|l| l.text.as_str()).collect();
    assert!(
        all.contains("from ?same") && all.contains("from ?other"),
        "{all}"
    );
    assert!(tab.screenshot(Some(&far), false)?.starts_with(b"\x89PNG"));
    assert!(
        tab.screenshot(Some("#other"), false)?
            .starts_with(b"\x89PNG")
    );
    Ok(())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn dialogs_and_tabs_wait_for_an_answer() -> Result<()> {
    let site = Site::start(&[
        (
            "/",
            r#"<button id=ask onclick="document.title=confirm('Really?')?'yes':'no'">Ask</button>
<button id=name onclick="document.title=prompt('Who?','me')">Name</button>
<button id=twice onclick="alert('same');alert('same');document.title='twice'">Twice</button>
<a id=out href="/two" target=_blank>Out</a>"#,
        ),
        ("/two", "<title>Two</title><p>two"),
    ]);
    let mut tab = site.open("/");
    let said = tab.click("#ask", "left", 1)?;
    assert!(said.contains("confirm \"Really?\""), "{said}");
    let held = failure(tab.look(&Look::Title));
    assert!(held.contains("dialog accept"), "{held}");
    assert!(tab.reached(&Wait::Idle).is_err());
    assert!(tab.dialog(Some((true, Some("x".into())))).is_err());
    tab.dialog(Some((true, None)))?;
    assert_eq!(tab.look(&Look::Title)?.page.unwrap(), "yes");
    assert!(tab.dialog(Some((true, None))).is_err());
    tab.click("#name", "left", 1)?;
    tab.dialog(Some((true, Some("Ada".into()))))?;
    assert_eq!(tab.look(&Look::Title)?.page.unwrap(), "Ada");
    tab.click("#ask", "left", 1)?;
    tab.dialog(Some((false, None)))?;
    assert_eq!(tab.look(&Look::Title)?.page.unwrap(), "no");
    tab.click("#twice", "left", 1)?;
    let said = tab.dialog(Some((true, None)))?;
    assert!(said.contains("asks with a dialog"), "{said}");
    tab.dialog(Some((true, None)))?;
    assert_eq!(tab.look(&Look::Title)?.page.unwrap(), "twice");

    let said = tab.click("#out", "left", 1)?;
    assert!(said.contains("Tab 2 opened"), "{said}");
    assert_eq!(tab.url()?, site.url("/"));
    assert!(tab.switch(2)?.contains("/two"));
    tab.until(Wait::Text("two".into(), true));
    assert!(tab.tabs().contains("* 2"));
    assert!(tab.close_tab(None)?.contains("* 1"));
    assert!(tab.close_tab(None).is_err());
    assert!(tab.switch(2).is_err());
    Ok(())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn the_console_and_requests_are_kept_from_the_start() -> Result<()> {
    let site = Site::start(&[
        (
            "/",
            r#"<script>console.log('first',{a:1,b:'x'},[1,2]);console.error('bad\n--- end');
fetch('/data',{headers:{Authorization:'Bearer s3cret','X-Trace':'t1'},method:'POST',body:'{"q":1}'}).then(r=>r.json()).then(()=>fetch('/missing'));
fetch('/hop');setTimeout(()=>{throw new TypeError('late')},10)</script><button onclick="console.error('clicked')">Go</button>"#,
        ),
        (
            "/data",
            "HTTP/1.1 200 OK\nContent-Type: application/json\nSet-Cookie: sid=abc123; Path=/\nConnection: close\n\n{\"answer\":42}",
        ),
        (
            "/hop",
            "HTTP/1.1 302 Found\nLocation: /data\nConnection: close\n\n",
        ),
        ("/two", "<p>two"),
    ]);
    let mut tab = site.open("/");
    tab.until(Wait::Idle);
    let lines = |page: Log| -> Vec<String> { page.lines.into_iter().map(|l| l.text).collect() };
    let all = lines(tab.console(false, 0, 50, false)?).join("\n");
    assert!(all.contains("first {a: 1, b: \"x\"} [1, 2]"), "{all}");
    assert!(all.contains("bad⏎--- end"), "{all}");
    let errors = lines(tab.console(true, 0, 50, false)?).join("\n");
    assert!(
        errors.contains("TypeError: late") && !errors.contains("first"),
        "{errors}"
    );
    let page = tab.console(true, 0, 1, false)?;
    assert!(page.lines.len() == 1 && page.earlier > 0);

    let sent = lines(tab.network(false, 0, 50, false)?);
    let find = |what: &str| {
        let line = sent.iter().find(|l| l.contains(what));
        let line = line.unwrap_or_else(|| panic!("no {what} in {sent:?}"));
        line[1..].split(' ').next().unwrap().parse::<u64>().unwrap()
    };
    assert!(
        sent[0].contains("200 GET") && sent[0].contains("document"),
        "{sent:?}"
    );
    let failed = lines(tab.network(true, 0, 50, false)?);
    assert!(
        failed.len() == 1 && failed[0].contains("404 GET"),
        "{failed:?}"
    );
    assert!(find("302 GET") < find("404 GET"));
    let post = find("200 POST");
    let details = tab.request(post, false)?.page.unwrap();
    assert!(
        !details.contains("s3cret") && !details.contains("abc123"),
        "{details}"
    );
    for part in ["Bearer [hidden", "X-Trace: t1", "{\"q\":1}", "sid=[hidden"] {
        assert!(details.contains(part), "{part} in {details}");
    }
    let open = tab.request(post, true)?.page.unwrap();
    assert!(open.contains("s3cret") && open.contains("abc123"), "{open}");
    assert_eq!(tab.body(post)?, b"{\"answer\":42}");
    assert!(tab.request(999, false).is_err() && tab.body(999).is_err());

    let said = tab.click("button", "left", 1)?;
    assert!(said.contains("1 new console error"), "{said}");
    tab.console(false, 0, 1, true)?;
    tab.network(false, 0, 1, true)?;
    assert!(tab.console(false, 0, 50, false)?.lines.is_empty());
    tab.open(&site.url("/two"))?;
    let sent = lines(tab.network(false, 0, 50, false)?);
    assert!(sent.len() == 1 && sent[0].contains("/two"), "{sent:?}");
    Ok(())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn pointers_files_sizes_and_pictures() -> Result<()> {
    let site = Site::start(&[(
        "/",
        r#"<body style="margin:0;height:3000px"><input type=file id=one><button id=pick onclick="many.click()">Choose files</button><input type=file id=many multiple hidden>
<div id=drag draggable=true ondragstart="event.dataTransfer.setData('text','cargo')" style="width:80px;height:40px;background:red">Native</div>
<div id=drop ondragover="event.preventDefault()" ondrop="event.preventDefault();this.textContent='got '+event.dataTransfer.getData('text')" style="width:80px;height:40px">Drop</div>
<div id=knob style="position:absolute;left:300px;top:100px;width:40px;height:40px;background:blue"></div>
<div id=menu onmouseenter="this.textContent='hovered'" style="width:90px">Menu</div>
<div id=list style="height:100px;overflow:auto"><div style="height:1000px">Long</div></div>
<script>let on=false;knob.onmousedown=()=>on=true;onmousemove=e=>{if(on)knob.style.left=e.clientX-20+'px'};onmouseup=()=>on=false;
document.title=innerWidth;onresize=()=>document.title=innerWidth+(navigator.maxTouchPoints>1?' touch':'')</script>"#,
    )]);
    let mut tab = site.open("/");
    let dir = tempfile::tempdir()?;
    let files: Vec<String> = ["a.txt", "b.txt"]
        .iter()
        .map(|name| {
            let path = dir.path().join(name);
            fs::write(&path, name).unwrap();
            path.to_str().unwrap().to_owned()
        })
        .collect();
    let names = "[...document.querySelectorAll('input')].map(i=>[...i.files].map(f=>f.name).join()).join('|')";
    let eval = |tab: &mut Browser, code: &str| {
        let deadline = Instant::now() + ACTION;
        tab.page("Runtime.evaluate", json!({"expression": code}), deadline)
            .unwrap()["result"]["value"]
            .take()
    };
    assert!(failure(tab.click("#one", "left", 1)).contains("upload"));
    assert!(failure(tab.upload("#one", &files)).contains("one file"));
    tab.upload("#one", &files[..1])?;
    tab.upload("#pick", &files)?;
    assert_eq!(eval(&mut tab, names), "a.txt|a.txt,b.txt");
    assert!(failure(tab.upload("#menu", &files)).contains("did not ask"));

    tab.hover("#menu")?;
    assert_eq!(tab.text("#menu"), "hovered");
    tab.drag("#drag", "#drop")?;
    assert_eq!(tab.text("#drop"), "got cargo");
    tab.drag("#knob", "#menu")?;
    let left = eval(&mut tab, "parseInt(knob.style.left)")
        .as_i64()
        .unwrap();
    assert!((0..=60).contains(&left), "{left}");

    assert!(tab.scroll(None, Some((0.0, 400.0)))?.contains("Scrolled"));
    assert_eq!(eval(&mut tab, "scrollY"), 400);
    tab.scroll(None, Some((0.0, -1e7)))?;
    assert!(
        tab.scroll(None, Some((0.0, -50.0)))?
            .contains("Nothing scrolled")
    );
    let said = tab.scroll(Some("#list"), Some((0.0, 200.0)))?;
    assert!(said.contains("200 of 900"), "{said}");
    assert_eq!(eval(&mut tab, "scrollY"), 0);

    let size = |png: &[u8]| {
        let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        (side(16), side(20))
    };
    assert_eq!(size(&tab.screenshot(Some("#drag"), false)?), (80, 40));
    let (width, height) = size(&tab.screenshot(None, true)?);
    assert!(width >= 1000 && height == 3000, "{width}x{height}");
    let said = tab.viewport(Some(View::parse("iphone-15", None, false)?))?;
    assert!(
        said.contains("393x852 at scale 3") && said.contains("980 wide"),
        "{said}"
    );
    assert_eq!(size(&tab.screenshot(None, false)?), (1179, 2556));
    tab.travel(0)?;
    assert!(
        eval(&mut tab, "navigator.userAgent")
            .as_str()
            .unwrap()
            .contains("iPhone")
    );
    tab.viewport(None)?;
    tab.travel(0)?;
    assert!(
        !eval(&mut tab, "navigator.userAgent")
            .as_str()
            .unwrap()
            .contains("iPhone")
    );
    assert_ne!(eval(&mut tab, "innerWidth"), 393);
    Ok(())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn waits_and_failed_pages_explain_themselves() -> Result<()> {
    let site = Site::start(&[
        (
            "/",
            r#"<p id=old>Loading</p><script>setTimeout(()=>{old.remove();document.body.insertAdjacentHTML('beforeend','<p id=new>Ready <b>now</b></p>')},300);history.replaceState(0,'','/?step=1');fetch('/slow')</script>"#,
        ),
        ("/slow", "late"),
        (
            "/file",
            "HTTP/1.1 200 OK\nContent-Type: application/octet-stream\nContent-Disposition: attachment; filename=x.bin\nConnection: close\n\nx",
        ),
        (
            "/push",
            "<button onclick=\"history.pushState(0,'','/push/2')\">Push</button>",
        ),
    ]);
    let mut tab = site.open("/");
    let (done, state) = tab.reached(&Wait::Idle)?;
    assert!(!done && state.contains("/slow"), "{state}");
    tab.until(Wait::Text("ready now".into(), true));
    tab.until(Wait::Selector("#new".into(), true));
    tab.until(Wait::Selector("#old".into(), false));
    tab.until(Wait::Text("Loading".into(), false));
    tab.until(Wait::Url("step=1".into()));
    tab.until(Wait::Idle);
    assert!(tab.reached(&Wait::Selector("a[".into(), true)).is_err());

    // Nothing listens on a port that was just given back.
    let free = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    let refused = failure(tab.open(&format!("http://{free}/")));
    assert!(refused.contains("net::ERR_CONNECTION_REFUSED"), "{refused}");
    assert!(failure(tab.url()).contains("did not load"));
    assert!(failure(tab.open("https://example.org/")).contains("local-only"));
    tab.open(&site.url("/push"))?;
    tab.click("button", "left", 1)?;
    assert!(tab.travel(-1)?.ends_with("/push\" \"\""));
    assert!(tab.travel(1)?.contains("/push/2"));
    assert!(failure(tab.travel(1)).contains("forward"));
    let refused = failure(tab.open(&site.url("/file")));
    assert!(
        refused.contains("could not open") || refused.contains("download"),
        "{refused}"
    );
    Ok(())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn a_page_that_asks_or_hangs_can_be_left() -> Result<()> {
    let site = Site::start(&[
        (
            "/",
            "<title>First</title><script>alert('hello')</script><p>after",
        ),
        (
            "/busy",
            "<title>Busy</title><button onclick='for(;;);'>Spin</button>",
        ),
        (
            "/file",
            "HTTP/1.1 200 OK\nContent-Type: application/x-sh\nContent-Disposition: attachment\nContent-Length: 2\nConnection: close\n\nls",
        ),
    ]);
    // The first page of a browser may ask before anything else can happen.
    let mut tab = site.open("/");
    let said = tab.place(true)?;
    assert!(
        said.contains("alert \"hello\"") && said.contains("dialog accept"),
        "{said}"
    );
    tab.dialog(Some((true, None)))?;
    assert_eq!(tab.look(&Look::Title)?.page.unwrap(), "First");
    let said = tab.open(&site.url("/"))?;
    assert!(said.contains("alert \"hello\""), "{said}");
    tab.dialog(Some((true, None)))?;
    let file = failure(tab.open(&site.url("/file")));
    assert!(file.contains("may be a download"), "{file}");

    tab.open(&site.url("/busy"))?;
    let stuck = failure(tab.click("button", "left", 1));
    assert!(stuck.contains("slc browser tab new URL"), "{stuck}");
    assert!(tab.new_tab(&site.url("/"))?.contains("alert"));
    tab.dialog(Some((true, None)))?;
    tab.titles();
    let tabs = tab.tabs();
    assert!(
        tabs.contains("\"Busy\"") && tabs.contains("\"First\""),
        "{tabs}"
    );
    Ok(())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn words_of_a_page_stay_out_of_suggested_commands() -> Result<()> {
    let site = Site::start(&[(
        "/",
        "<button id=b>Pay</button><div id='x$(touch pwned) now' style='position:fixed;inset:0'>Hi</div>",
    )]);
    let mut tab = site.open("/");
    let covered = failure(tab.click("#b", "left", 1));
    assert!(
        covered.contains("covered by \"div#x$(touch pwned) now\" \"Hi\"")
            && covered.ends_with("after slc browser snapshot"),
        "{covered}"
    );
    // Only an element that was there can be gone.
    tab.view(true);
    let gone = |tab: &mut Browser, target: &str| tab.reached(&Wait::Selector(target.into(), false));
    assert!(failure(gone(&mut tab, "@e99")).contains("not from a snapshot"));
    let button = at(&tab.view(true), "Pay");
    assert!(!gone(&mut tab, &button)?.0);
    tab.open(&site.url("/"))?;
    tab.view(true);
    assert!(gone(&mut tab, &button)?.0);
    Ok(())
}
