//! Tests never touch the real ~/.foreshell: each gets its own folder.
use crate::config::Home;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

pub struct Dir(PathBuf);

impl Dir {
    pub fn new() -> Dir {
        static N: AtomicU32 = AtomicU32::new(0);
        // Short, because socket paths have to be.
        let p = PathBuf::from(format!("/tmp/fst{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&p).unwrap();
        Dir(p)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn home(&self) -> Home {
        Home(self.0.clone())
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ------------------------------------------- a server that talks like Ollama
use crate::util::lock;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex};

pub struct Fake {
    pub url: String,
    pub seen: Arc<Mutex<Vec<(String, Value)>>>, // questions: head and body
    pub answer: Arc<Mutex<String>>,
    pub status: Arc<Mutex<u16>>,
}

pub fn fake_server() -> Fake {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let f = Fake {
        url: format!("http://{}/v1", l.local_addr().unwrap()),
        seen: Default::default(),
        answer: Arc::new(Mutex::new("tar -czf backup.tgz backup".into())),
        status: Arc::new(Mutex::new(200)),
    };
    let (seen, answer, status) = (f.seen.clone(), f.answer.clone(), f.status.clone());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut r = BufReader::new(s.try_clone().unwrap());
            let (mut head, mut n) = (String::new(), 0);
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                    n = v.trim().parse().unwrap();
                }
                head += &line;
            }
            let mut body = vec![0; n];
            r.read_exact(&mut body).unwrap();
            let (code, reply) = if head.starts_with("GET") {
                (200, json!({"data": [{"id": "tiny"}, {"id": "big"}]}))
            } else {
                lock(&seen).push((head, serde_json::from_slice(&body).unwrap()));
                (*lock(&status), json!({"choices": [{"message": {"content": *lock(&answer)}}]}))
            };
            let reply = reply.to_string();
            let _ = write!(&s, "HTTP/1.1 {code} X\r\nLocation: /elsewhere\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
        }
    });
    f
}
