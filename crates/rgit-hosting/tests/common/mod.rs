//! A small server on this computer. No real service and no real account is touched.
#![allow(clippy::unwrap_used, reason = "a failed setup must fail the test")]

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::TcpListener,
    sync::{Arc, Mutex},
};

use rgit_hosting::{Client, Project, Service};
use serde_json::Value;

pub type Asked = Arc<Mutex<Vec<(String, Value)>>>;

/// Answers every call by the first line that begins like it, and writes down what was asked.
/// What is not in the list is refused.
pub fn serve(answers: Vec<(&'static str, Value)>) -> (String, Asked) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked = Asked::default();
    let written = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let (mut first, mut length) = (String::new(), 0);
            reader.read_line(&mut first).unwrap();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let Some((name, value)) = line.trim().split_once(": ") else {
                    break;
                };
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.parse().unwrap();
                }
            }
            let mut sent = vec![0; length];
            reader.read_exact(&mut sent).unwrap();
            let first = first.trim().trim_end_matches(" HTTP/1.1").to_owned();
            let answer = answers.iter().find(|(start, _)| first.starts_with(start));
            let (status, body) = match answer {
                Some((_, body)) => ("200 OK", body.to_string()),
                None => ("404 Not Found", r#"{"message":"Not here"}"#.to_owned()),
            };
            let sent = serde_json::from_slice(&sent).unwrap_or_default();
            written.lock().unwrap().push((first, sent));
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (base, asked)
}

pub fn setup(service: Service, answers: Vec<(&'static str, Value)>) -> (Client, Project, Asked) {
    let (base, asked) = serve(answers);
    let client = Client::at(service, "test", base, "secret");
    let project = Project {
        service,
        host: "test".into(),
        path: match service {
            Service::Azure => "org/My%20Area/_git/engine".into(),
            _ => "ada/engine".into(),
        },
    };
    (client, project, asked)
}
