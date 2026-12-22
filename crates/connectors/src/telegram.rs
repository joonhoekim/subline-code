//! The part of the Telegram Bot API that slc uses.
//! <https://core.telegram.org/bots/api>
use crate::{Failure, curl};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

/// The longest message, in UTF-16 units.
pub const MESSAGE: usize = 4096;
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
    /// Anything slc has no use for, such as a picture or a group.
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub chat: i64,
    pub name: String,
    pub text: String,
    /// When it was sent, in seconds since the Unix epoch.
    pub date: i64,
    /// The message it answers.
    pub reply_to: Option<i64>,
    /// Somebody else may have written it.
    pub forwarded: bool,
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

fn message(value: &Value) -> Option<Message> {
    let chat = private(&value["chat"])?;
    let from = &value["from"];
    // Who writes in a private chat has the number of the chat.
    if from["id"].as_i64() != Some(chat) || from["is_bot"] == true {
        return None;
    }
    Some(Message {
        chat,
        name: from["first_name"].as_str().unwrap_or_default().into(),
        text: value["text"].as_str()?.into(),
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

    fn call(&self, method: &str, body: Value, time: Duration) -> Result<Value, Failure> {
        let url = format!("{}/bot{}/{method}", self.server, self.token);
        let hide = |text: String| text.replace(&self.token, "TOKEN");
        let answer = curl::post(&url, &body.to_string(), time).map_err(|e| match e {
            Failure::Network(why) => Failure::Network(hide(why)),
            other => other,
        })?;
        let answer: Answer = serde_json::from_slice(&answer)
            .map_err(|_| Failure::Network("the answer is not from the Bot API".into()))?;
        if answer.ok {
            return Ok(answer.result);
        }
        Err(match answer.parameters.and_then(|p| p.retry_after) {
            Some(seconds) => Failure::Busy(seconds),
            None => Failure::Refused(answer.error_code, hide(answer.description)),
        })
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
            let row = |b: &Button| json!([{ "text": b.label, "callback_data": b.data }]);
            let rows: Vec<_> = buttons.iter().map(row).collect();
            body["reply_markup"] = json!({ "inline_keyboard": rows });
        }
        let sent = self.quick("sendMessage", body)?;
        Ok(sent["message_id"].as_i64().unwrap_or_default())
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
