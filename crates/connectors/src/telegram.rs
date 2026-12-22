//! The part of the Telegram Bot API that slc uses.
//! <https://core.telegram.org/bots/api>
use crate::{Failure, curl};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

/// The longest message, in UTF-16 units.
pub const MESSAGE: usize = 4096;
/// The longest text below a file, in UTF-16 units.
pub const CAPTION: usize = 1024;
/// The largest file a bot can get and send, and the largest one shown as a
/// picture, in bytes.
pub const GET: u64 = 20 * 1000 * 1000;
pub const SEND: u64 = 50 * 1000 * 1000;
pub const PICTURE: u64 = 10 * 1000 * 1000;
/// How long a file may take.
const FILE_TIME: Duration = Duration::from_secs(180);
/// The longest data of a button, in bytes.
pub const DATA: usize = 64;

#[derive(Clone)]
pub struct Bot {
    token: String,
    server: String,
}

// The token must not end up in a log by accident.
impl std::fmt::Debug for Bot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bot({})", self.server)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub id: i64,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Message(Message),
    Press(Press),
    /// Anything slc has no use for, such as a sticker or a group.
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub chat: i64,
    pub name: String,
    /// What was written, also below a file.
    pub text: String,
    pub file: Option<File>,
    /// Files that were sent together arrive as messages with the same mark.
    pub album: Option<String>,
    /// When it was sent, in seconds since the Unix epoch.
    pub date: i64,
    /// The message it answers.
    pub reply_to: Option<i64>,
    /// Somebody else may have written it.
    pub forwarded: bool,
}

/// A file that waits to be got. The sender's program names it.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub id: String,
    pub name: String,
    pub size: Option<u64>,
    /// Whether the sender's program calls it a picture or a video.
    pub picture: bool,
}

/// A button below a message of the bot.
#[derive(Clone, Debug, PartialEq)]
pub struct Press {
    pub id: String,
    pub chat: i64,
    pub message: i64,
    pub data: String,
}

pub struct Button {
    pub label: String,
    pub data: String,
}

#[derive(Deserialize)]
struct Answer {
    ok: bool,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error_code: u32,
    #[serde(default)]
    description: String,
    parameters: Option<Parameters>,
}

#[derive(Deserialize)]
struct Parameters {
    retry_after: Option<u64>,
}

/// Whether a text has the form of a token, which is part of an address.
pub fn token(text: &str) -> bool {
    text.split_once(':').is_some_and(|(id, secret)| {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && (20..=100).contains(&secret.len())
            && secret.bytes().all(plain)
    })
}

/// Only one person writes in a private chat. In a group others could.
fn private(chat: &Value) -> Option<i64> {
    let id = chat["id"].as_i64()?;
    (chat["type"] == "private").then_some(id)
}

fn file(value: &Value) -> Option<File> {
    let of = |file: &Value, name: &str| {
        Some(File {
            id: file["file_id"].as_str()?.into(),
            name: file["file_name"].as_str().unwrap_or(name).into(),
            size: file["file_size"].as_u64(),
            picture: {
                let kind = file["mime_type"].as_str().unwrap_or(name);
                let mut kinds = ["image/", "video/", "photo.", "video."].iter();
                kinds.any(|k| kind.starts_with(k))
            },
        })
    };
    // The same picture in several sizes, the largest last.
    let sizes = value["photo"].as_array().into_iter().flatten().rev();
    let photo = sizes
        .filter_map(|size| of(size, "photo.jpg"))
        .find(|file| file.size.is_none_or(|size| size <= GET));
    let kinds = [
        // An animation comes as a document too, for older programs.
        ("document", "file"),
        ("video", "video.mp4"),
        ("audio", "audio.mp3"),
        ("voice", "voice.ogg"),
        ("video_note", "video.mp4"),
    ];
    photo.or_else(|| {
        let mut kinds = kinds.iter();
        kinds.find_map(|(kind, name)| of(&value[*kind], name))
    })
}

fn message(value: &Value) -> Option<Message> {
    let chat = private(&value["chat"])?;
    let from = &value["from"];
    // Who writes in a private chat has the number of the chat.
    if from["id"].as_i64() != Some(chat) || from["is_bot"] == true {
        return None;
    }
    let file = file(value);
    let text = value["text"].as_str().or(value["caption"].as_str());
    if text.is_none() && file.is_none() {
        return None;
    }
    Some(Message {
        chat,
        name: from["first_name"].as_str().unwrap_or_default().into(),
        text: text.unwrap_or_default().into(),
        file,
        album: value["media_group_id"].as_str().map(Into::into),
        date: value["date"].as_i64()?,
        reply_to: value["reply_to_message"]["message_id"].as_i64(),
        forwarded: !(value["forward_origin"].is_null() && value["forward_date"].is_null()),
    })
}

fn press(value: &Value) -> Option<Press> {
    let chat = private(&value["message"]["chat"])?;
    if value["from"]["id"].as_i64() != Some(chat) {
        return None;
    }
    Some(Press {
        id: value["id"].as_str()?.into(),
        chat,
        message: value["message"]["message_id"].as_i64()?,
        data: value["data"].as_str()?.into(),
    })
}

fn update(value: &Value) -> Option<Update> {
    let what = message(&value["message"]).map(What::Message);
    let what = what.or_else(|| press(&value["callback_query"]).map(What::Press));
    Some(Update {
        id: value["update_id"].as_i64()?,
        what: what.unwrap_or(What::Other),
    })
}

impl Bot {
    /// `server` is another one than Telegram's in a test.
    pub fn new(token: &str, server: Option<&str>) -> Self {
        Self {
            token: token.into(),
            server: server.unwrap_or("https://api.telegram.org").into(),
        }
    }

    fn hide(&self, text: &str) -> String {
        text.replace(&self.token, "TOKEN")
    }

    /// What comes of `ask`, which gets the address of a method.
    fn result(
        &self,
        method: &str,
        ask: impl FnOnce(&str) -> Result<Vec<u8>, Failure>,
    ) -> Result<Value, Failure> {
        let answer = self.ask(&format!("bot{}/{method}", self.token), ask)?;
        let answer: Answer = serde_json::from_slice(&answer)
            .map_err(|_| Failure::Network("the answer is not from the Bot API".into()))?;
        if answer.ok {
            return Ok(answer.result);
        }
        let why = self.hide(&answer.description);
        Err(match answer.parameters.and_then(|p| p.retry_after) {
            Some(seconds) => Failure::Busy(seconds),
            // Trouble of the service itself, which passes.
            None if answer.error_code >= 500 => Failure::Network(why),
            None => Failure::Refused(answer.error_code, why),
        })
    }

    fn ask(
        &self,
        path: &str,
        ask: impl FnOnce(&str) -> Result<Vec<u8>, Failure>,
    ) -> Result<Vec<u8>, Failure> {
        ask(&format!("{}/{path}", self.server)).map_err(|e| match e {
            Failure::Network(why) => Failure::Network(self.hide(&why)),
            other => other,
        })
    }

    fn call(&self, method: &str, body: Value, time: Duration) -> Result<Value, Failure> {
        self.result(method, |url| curl::post(url, &body.to_string(), time))
    }

    fn quick(&self, method: &str, body: Value) -> Result<Value, Failure> {
        self.call(method, body, Duration::from_secs(30))
    }

    /// The name of the bot, which also shows that the token is good.
    pub fn name(&self) -> Result<String, Failure> {
        let me = self.quick("getMe", json!({}))?;
        Ok(me["username"].as_str().unwrap_or_default().into())
    }

    /// Wait up to `wait` for updates from `offset` on. This confirms all
    /// earlier ones, and the service forgets them.
    pub fn updates(&self, offset: i64, wait: Duration) -> Result<Vec<Update>, Failure> {
        let body = json!({
            "offset": offset,
            "timeout": wait.as_secs(),
            "allowed_updates": ["message", "callback_query"],
        });
        let result = self.call("getUpdates", body, wait + Duration::from_secs(15))?;
        let list = result.as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(list.iter().filter_map(update).collect())
    }

    /// Send plain text with one button in each row. Returns the message's number.
    pub fn send(&self, chat: i64, text: &str, buttons: &[Button]) -> Result<i64, Failure> {
        let mut body = json!({
            "chat_id": chat,
            "text": text,
            "link_preview_options": { "is_disabled": true },
        });
        if !buttons.is_empty() {
            body["reply_markup"] = keyboard(buttons);
        }
        let sent = self.quick("sendMessage", body)?;
        Ok(sent["message_id"].as_i64().unwrap_or_default())
    }

    /// Put another text and other buttons in place of a message's. The phone
    /// makes no sound for it.
    pub fn edit(
        &self,
        chat: i64,
        message: i64,
        text: &str,
        buttons: &[Button],
    ) -> Result<(), Failure> {
        let body = json!({
            "chat_id": chat,
            "message_id": message,
            "text": text,
            "link_preview_options": { "is_disabled": true },
            "reply_markup": keyboard(buttons),
        });
        match self.quick("editMessageText", body) {
            // An earlier try arrived and its answer did not.
            Err(Failure::Refused(400, why)) if why.contains("message is not modified") => Ok(()),
            other => other.map(drop),
        }
    }

    /// The bytes of a file somebody sent, at most `GET` of them.
    pub fn get(&self, file: &File) -> Result<Vec<u8>, Failure> {
        let found = self.quick("getFile", json!({ "file_id": file.id }))?;
        let path = found["file_path"].as_str().unwrap_or_default();
        // It becomes part of an address, beside the token.
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"/_-.".contains(&b);
        if path.is_empty() || !path.bytes().all(plain) || path.split('/').any(|p| p == "..") {
            return Err(Failure::Network("the service named no file".into()));
        }
        self.ask(&format!("file/bot{}/{path}", self.token), |url| {
            curl::get(url, GET, FILE_TIME)
        })
    }

    /// Send a file with a text below it. As a picture it is shown in the chat,
    /// made smaller by the service.
    pub fn send_file(
        &self,
        chat: i64,
        path: &Path,
        name: &str,
        text: &str,
        picture: bool,
    ) -> Result<(), Failure> {
        let (method, field) = match picture {
            true => ("sendPhoto", "photo"),
            false => ("sendDocument", "document"),
        };
        let chat = chat.to_string();
        let mut fields = vec![("chat_id", chat.as_str())];
        if !text.is_empty() {
            fields.push(("caption", text));
        }
        self.result(method, |url| {
            curl::post_file(url, &fields, (field, path, name), FILE_TIME)
        })
        .map(drop)
    }

    /// Take the buttons off a message.
    pub fn strip(&self, chat: i64, message: i64) -> Result<(), Failure> {
        let body = json!({ "chat_id": chat, "message_id": message });
        self.quick("editMessageReplyMarkup", body).map(drop)
    }

    /// End the wait the phone shows after a press.
    pub fn pressed(&self, press: &str) -> Result<(), Failure> {
        self.quick("answerCallbackQuery", json!({ "callback_query_id": press }))
            .map(drop)
    }
}

fn keyboard(buttons: &[Button]) -> Value {
    let row = |b: &Button| json!([{ "text": b.label, "callback_data": b.data }]);
    let rows: Vec<_> = buttons.iter().map(row).collect();
    json!({ "inline_keyboard": rows })
}

/// Cut a text into messages, at the end of a line where there is one.
pub fn pieces(text: &str) -> Vec<String> {
    let mut pieces = vec![];
    let mut rest = text;
    while !rest.is_empty() {
        let mut units = 0;
        let end = rest.char_indices().find_map(|(at, c)| {
            units += c.len_utf16();
            (units > MESSAGE).then_some(at)
        });
        let Some(end) = end else {
            pieces.push(rest.to_owned());
            break;
        };
        let line = rest[..end].rfind('\n').map(|at| at + 1);
        // The service refuses a message without any visible character.
        let line = line.filter(|at| !rest[..*at].trim().is_empty());
        let (piece, next) = rest.split_at(line.unwrap_or(end));
        pieces.push(piece.to_owned());
        rest = next;
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
    };

    const TOKEN: &str = "42:abcdefghijklmnopqrstuvwxyz";

    /// Answers one request and returns its path and body.
    fn once(answer: &'static str) -> (Bot, thread::JoinHandle<(String, Value)>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", server.local_addr().unwrap());
        let served = thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut first, mut length) = (String::new(), 0);
            reader.read_line(&mut first).unwrap();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let line = line.trim().to_lowercase();
                if let Some(n) = line.strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                if line.is_empty() {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let size = answer.len();
            write!(
                stream,
                "HTTP/1.1 400 X\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{answer}"
            )
            .unwrap();
            (first, serde_json::from_slice(&body).unwrap())
        });
        (Bot::new(TOKEN, Some(&address)), served)
    }

    #[test]
    fn a_message_arrives_with_every_character_and_its_buttons() {
        let (bot, served) = once(r#"{"ok":true,"result":{"message_id":9}}"#);
        let text = "한\n\"quoted\" \\n @file\t\u{1b}";
        let button = Button {
            label: "Yes".into(),
            data: "a:1".into(),
        };
        assert_eq!(bot.send(5, text, &[button]), Ok(9));
        let (path, body) = served.join().unwrap();
        assert!(path.starts_with(&format!("POST /bot{TOKEN}/sendMessage ")));
        assert_eq!(body["text"], text);
        let button = &body["reply_markup"]["inline_keyboard"][0][0];
        assert_eq!(button["callback_data"], "a:1");
    }

    #[test]
    fn only_a_person_in_a_private_chat_is_heard() {
        let (bot, served) = once(
            r#"{"ok":true,"result":[
            {"update_id":1,"message":{"chat":{"id":5,"type":"private"},"from":{"id":5,"first_name":"A"},"text":"hi","date":7,"reply_to_message":{"message_id":3}}},
            {"update_id":2,"message":{"chat":{"id":-5,"type":"group"},"from":{"id":5},"text":"hi","date":7}},
            {"update_id":3,"callback_query":{"id":"x","from":{"id":5},"data":"d","message":{"message_id":4,"chat":{"id":5,"type":"private"}}}},
            {"update_id":4,"callback_query":{"id":"x","from":{"id":6},"data":"d","message":{"message_id":4,"chat":{"id":5,"type":"private"}}}},
            {"update_id":5,"message":{"chat":{"id":5,"type":"private"},"from":{"id":5},"date":7,"photo":[]}}]}"#,
        );
        let updates = bot.updates(1, Duration::from_secs(0)).unwrap();
        assert_eq!(served.join().unwrap().1["offset"], 1);
        let ids: Vec<_> = updates.iter().map(|u| u.id).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5]);
        assert!(
            matches!(&updates[0].what, What::Message(m) if m.reply_to == Some(3) && !m.forwarded)
        );
        assert!(matches!(&updates[2].what, What::Press(p) if p.data == "d"));
        for i in [1, 3, 4] {
            assert_eq!(updates[i].what, What::Other);
        }
    }

    #[test]
    fn a_file_has_a_name_a_size_and_the_words_below_it() {
        let read = |mut value: Value| {
            value["chat"] = json!({"id": 5, "type": "private"});
            value["from"] = json!({"id": 5});
            value["date"] = json!(7);
            message(&value)
        };
        let size = |id: &str, size: u64| json!({"file_id": id, "file_size": size});
        let photo = json!([size("s", 9), size("m", 900), size("l", GET + 1)]);
        let photo = read(json!({"photo": photo, "caption": "/send 1", "media_group_id": "g"}));
        let photo = photo.unwrap();
        assert_eq!(
            (photo.text.as_str(), photo.album.as_deref()),
            ("/send 1", Some("g"))
        );
        let file = photo.file.unwrap();
        assert_eq!(
            (file.id.as_str(), file.name.as_str(), file.size),
            ("m", "photo.jpg", Some(900))
        );
        let document = read(json!({"document": {"file_id": "d", "file_name": "../a b"}})).unwrap();
        assert_eq!(
            (document.text.as_str(), document.file.unwrap().name.as_str()),
            ("", "../a b")
        );
        let of = |kind: &str| {
            let file = json!({"file_id": "d", "file_name": "a", "mime_type": kind});
            read(json!({"document": file})).unwrap().file.unwrap()
        };
        assert!(of("image/jxl").picture && !of("text/plain").picture);
        assert!(
            read(json!({"photo": [size("s", 9)]}))
                .unwrap()
                .file
                .unwrap()
                .picture
        );
        assert!(read(json!({"sticker": {"file_id": "x"}})).is_none());
        assert!(read(json!({"photo": []})).is_none());
    }

    #[test]
    fn a_failure_never_names_the_token() {
        let (bot, served) = once(
            r#"{"ok":false,"error_code":401,"description":"bad 42:abcdefghijklmnopqrstuvwxyz"}"#,
        );
        assert_eq!(bot.name(), Err(Failure::Refused(401, "bad TOKEN".into())));
        served.join().unwrap();
        let (bot, served) = once(r#"{"ok":false,"error_code":429,"parameters":{"retry_after":3}}"#);
        assert_eq!(bot.name(), Err(Failure::Busy(3)));
        served.join().unwrap();
        // Nobody listens there any more.
        let error = bot.name().unwrap_err();
        assert!(matches!(&error, Failure::Network(_)));
        assert!(!format!("{error} {bot:?}").contains(TOKEN));
        assert!(token(TOKEN) && !token("42:short") && !token(&format!("{TOKEN}/x")));
    }

    #[test]
    fn a_change_that_was_made_already_is_done_and_trouble_there_passes() {
        let (bot, served) = once(
            r#"{"ok":false,"error_code":400,"description":"Bad Request: message is not modified: specified new message content and reply markup are exactly the same"}"#,
        );
        assert_eq!(bot.edit(5, 1, "It works.", &[]), Ok(()));
        served.join().unwrap();
        let (bot, served) =
            once(r#"{"ok":false,"error_code":400,"description":"message to edit not found"}"#);
        let gone = bot.edit(5, 1, "It works.", &[]);
        assert!(matches!(gone, Err(Failure::Refused(400, _))));
        served.join().unwrap();
        let (bot, served) = once(r#"{"ok":false,"error_code":502,"description":"Bad Gateway"}"#);
        let trouble = bot.edit(5, 1, "It works.", &[]);
        assert!(matches!(trouble, Err(Failure::Network(_))), "{trouble:?}");
        served.join().unwrap();
    }

    #[test]
    fn a_long_text_is_cut_into_messages_without_losing_any_of_it() {
        let lines = "x".repeat(3000) + "\n" + &"y".repeat(3000);
        let cut = pieces(&lines);
        assert_eq!(cut.concat(), lines);
        assert!(cut[0].ends_with("x\n"));
        let wide = "😀".repeat(5000);
        let cut = pieces(&wide);
        assert_eq!(cut.concat(), wide);
        assert!(cut.iter().all(|p| p.encode_utf16().count() <= MESSAGE));
        assert!(pieces("").is_empty());
    }
}
