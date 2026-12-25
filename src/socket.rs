//! The keeper's socket, `sock` in its folder: how a one-shot command talks to the keeper running on
//! this machine. The command writes a line, a JSON array of its words; the keeper answers with a
//! line, `{"Ok": ...}` or `{"Err": "why"}`, and hangs up.

use std::path::{Path, PathBuf};

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::{Actor, Task};

/// The longest line a command may write
const LINE: u64 = 64 * 1024;

/// The socket, answering. Dropping it removes it
pub struct Socket {
    path: PathBuf,
    _serving: Task,
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Socket {
    /// Only whoever holds the folder's lock may: a socket that's there is a dead keeper's
    pub(crate) fn open(path: &Path, actor: Actor) -> Result<Socket, String> {
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let serving = Task(tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let actor = actor.clone();
                        tokio::spawn(async move { serve(actor, stream).await });
                    }
                    // out of files, say: not a reason to stop answering, nor to spin
                    Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
                }
            }
        }));
        Ok(Socket { path: path.to_path_buf(), _serving: serving })
    }
}

async fn serve(actor: Actor, stream: UnixStream) {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    let _ = BufReader::new(read.take(LINE)).read_line(&mut line).await;
    let r = match serde_json::from_str::<Vec<String>>(&line) {
        Ok(words) => answer(&actor, &words.iter().map(String::as_str).collect::<Vec<_>>()).await,
        Err(e) => Err(format!("not a command: {e}")),
    };
    if let Ok(mut out) = serde_json::to_string(&r) {
        out.push('\n');
        let _ = write.write_all(out.as_bytes()).await;
    }
}

async fn answer(actor: &Actor, words: &[&str]) -> Result<Value, String> {
    let json = |r: Result<Value, serde_json::Error>| r.map_err(|e| e.to_string());
    match words {
        ["ls"] => json(serde_json::to_value(actor.ls().await?)),
        ["restart", app] => actor.restart(app).await.map(|_| Value::Null),
        ["events", app] => json(serde_json::to_value(actor.events(app).await?)),
        _ => Err(format!("this keeper has no command {words:?}: is it older than the one asking?")),
    }
}

/// Ask the keeper in this folder
pub async fn ask(home: &Path, words: &[&str]) -> Result<Value, String> {
    let gone = |_| format!("no keeper is running, in {}", home.display());
    let mut stream = UnixStream::connect(home.join("sock")).await.map_err(gone)?;
    let mut line = serde_json::to_string(words).map_err(|e| e.to_string())?;
    line.push('\n');
    stream.write_all(line.as_bytes()).await.map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).await.map_err(|e| e.to_string())?;
    if reply.is_empty() {
        return Err("the keeper stopped before it answered".to_string());
    }
    serde_json::from_str::<Result<Value, String>>(&reply).map_err(|e| format!("the keeper's answer: {e}"))?
}
