use super::*;
use std::{
    io::{self, Read, Write},
    net::TcpListener,
};

#[test]
fn checks_browser_policy_before_launch() {
    assert!(Browser::open("https://example.org/", true, &env::temp_dir(), true).is_err());
    assert!(
        Browser::open(
            "http://user:secret@localhost/",
            true,
            &env::temp_dir(),
            false
        )
        .is_err()
    );
}

fn serve(server: TcpListener) -> io::Result<()> {
    server.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let mut socket = match server.accept() {
            Ok((socket, _)) => socket,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(e) => return Err(e),
        };
        socket.set_read_timeout(Some(Duration::from_millis(300)))?;
        socket.set_write_timeout(Some(Duration::from_secs(1)))?;
        // Chrome may preconnect without sending an HTTP request.
        let mut request = [0; 4096];
        let Ok(n) = socket.read(&mut request) else {
            continue;
        };
        if request[..n].starts_with(b"GET / ") {
            socket
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: /form\r\nConnection: close\r\n\r\n")?;
        } else if request[..n].starts_with(b"GET /form ") {
            socket.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n",
            )?;
            return socket.write_all(br#"<link rel="icon" href="data:,">
<input id="name" oninput="this.dataset.edited='yes'">
<button onclick="const n=document.getElementById('name'); if(n.dataset.edited && n.value===&quot;O'Reilly &lt;script&gt;&quot;) location.hash='clicked'">Submit</button>"#);
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

#[test]
#[ignore = "requires Chrome or Chromium with sandbox support"]
fn headless_tab_stays_bound_to_its_target() -> Result<()> {
    let server = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/", server.local_addr()?);
    let fixture = thread::spawn(move || serve(server));
    let mut tab = Browser::open(&url, true, &env::temp_dir(), true)?;
    fixture.join().unwrap()?;
    let profile = tab._profile.path().to_owned();
    assert!(tab.alive());
    assert_eq!(tab.url()?, format!("{url}form"));
    tab.fill("#name", "O'Reilly <script>")?;
    assert!(tab.click("button'").is_err());
    tab.click("button")?;
    assert_eq!(tab.url()?, format!("{url}form#clicked"));
    tab.show()?;
    assert!(tab.screenshot()?.starts_with(b"\x89PNG"));

    let deadline = Instant::now() + ACTION;
    tab.page(
        "Page.navigate",
        json!({"url":"data:text/html,<input>"}),
        deadline,
    )?;
    assert!(tab.url().is_err());
    assert!(tab.fill("input", "private").is_err());
    assert!(tab.click("input").is_err());
    assert!(tab.screenshot().is_err());

    tab.pipe.call(
        None,
        "Target.createTarget",
        json!({"url":"about:blank"}),
        deadline,
    )?;
    tab.pipe.call(
        None,
        "Target.closeTarget",
        json!({"targetId":tab.target}),
        deadline,
    )?;
    while tab.alive() {
        ensure!(Instant::now() < deadline, "closed target still alive");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(tab.show().is_err());
    assert!(tab.url().is_err());
    drop(tab);
    assert!(!profile.exists());
    Ok(())
}
