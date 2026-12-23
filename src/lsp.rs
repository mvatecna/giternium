//! Un petit client LSP, pour une seule question : où ce nom est-il défini ?
//!
//! Le serveur ne démarre qu'à la première demande, et reste ouvert ensuite.

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    io::{BufReader, Write as _},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicI64, Ordering},
        mpsc,
    },
    time::Duration,
};

use serde_json::{Value, json};

use crate::{env, strings};

const ANSWER: Duration = Duration::from_secs(30);
/// Un gros projet Rust met du temps à être lu la première fois.
const READY: Duration = Duration::from_secs(180);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    TypeScript,
}

pub fn language(path: &str) -> Option<Language> {
    match Path::new(path).extension()?.to_str()? {
        "rs" => Some(Language::Rust),
        "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Some(Language::TypeScript),
        _ => None,
    }
}

fn language_id(path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("rs") => "rust",
        Some("tsx") => "typescriptreact",
        Some("jsx") => "javascriptreact",
        Some("js" | "mjs" | "cjs") => "javascript",
        _ => "typescript",
    }
}

/// Une position, comptée comme dans LSP : lignes depuis 0, colonnes en UTF-16.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub line: u32,
    pub column: u32,
}

/// Les serveurs d'un dépôt.
pub struct Client {
    root: PathBuf,
    servers: Mutex<HashMap<Language, Arc<Server>>>,
}

impl Client {
    pub fn new(root: PathBuf) -> Self {
        Self { root, servers: Mutex::default() }
    }

    pub fn is_ready(&self, language: Language) -> bool {
        self.servers.lock().unwrap().get(&language).is_some_and(|server| *server.ready.0.lock().unwrap())
    }

    /// Bloquant : à appeler en tâche de fond. `text` est le contenu du fichier.
    pub fn definition(&self, path: &Path, text: &str, line: u32, column: u32) -> Result<Vec<Location>, String> {
        let Some(language) = path.to_str().and_then(language) else { return Ok(vec![]) };
        let server = {
            let mut servers = self.servers.lock().unwrap();
            if servers.get(&language).is_some_and(|server| !server.alive()) {
                servers.remove(&language);
            }
            match servers.get(&language) {
                Some(server) => server.clone(),
                None => {
                    let (program, args, options) = program(language);
                    let path = env::find(program, None).ok_or_else(|| strings::server_missing(program))?;
                    // Un raccourci de rustup sans le composant existe, mais s'arrête aussitôt.
                    let server = Server::start(&path, args, options, &self.root)
                        .map(Arc::new)
                        .map_err(|_| strings::server_missing(program))?;
                    servers.insert(language, server.clone());
                    server
                }
            }
        };
        server.definition(path, text, line, column)
    }
}

fn program(language: Language) -> (&'static str, &'static [&'static str], Value) {
    match language {
        // Lire un dépôt ne doit pas lancer ses scripts de compilation.
        Language::Rust => (
            "rust-analyzer",
            &[],
            json!({
                "cargo": {"buildScripts": {"enable": false}},
                "procMacro": {"enable": false},
                "checkOnSave": false,
                "cachePriming": {"enable": false},
            }),
        ),
        Language::TypeScript => ("typescript-language-server", &["--stdio"], json!({})),
    }
}

type Answers = Arc<Mutex<HashMap<i64, mpsc::Sender<Result<Value, String>>>>>;

struct Server {
    child: Mutex<Child>,
    stdin: Arc<Mutex<ChildStdin>>,
    answers: Answers,
    next: AtomicI64,
    /// Documents ouverts : version et empreinte du dernier texte envoyé.
    documents: Mutex<HashMap<PathBuf, (i64, u64)>>,
    ready: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = send(&self.stdin, &json!({"jsonrpc": "2.0", "method": "exit"}));
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn send(stdin: &Mutex<ChildStdin>, message: &Value) -> Result<(), String> {
    let body = message.to_string();
    let mut stdin = stdin.lock().unwrap();
    write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len())
        .and_then(|()| stdin.flush())
        .map_err(|error| error.to_string())
}

impl Server {
    fn start(program: &Path, args: &[&str], options: Value, root: &Path) -> Result<Self, String> {
        let mut child = env::command(program)
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("{} : {error}", program.display()))?;
        let stdin = Arc::new(Mutex::new(child.stdin.take().expect("stdin est un tube")));
        let stdout = BufReader::new(child.stdout.take().expect("stdout est un tube"));
        let answers = Answers::default();
        // Seul rust-analyzer dit quand il a fini de lire le projet.
        let announces = options.get("procMacro").is_some();
        let ready = Arc::new((Mutex::new(!announces), Condvar::new()));
        std::thread::spawn({
            let (stdin, answers, ready, options) = (stdin.clone(), answers.clone(), ready.clone(), options.clone());
            move || listen(stdout, &stdin, &answers, &ready, &options)
        });
        let server =
            Self { child: Mutex::new(child), stdin, answers, next: AtomicI64::new(1), documents: Mutex::default(), ready };
        let uri = uri(root);
        server.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": uri,
                "workspaceFolders": [{"uri": uri, "name": "giternium"}],
                "initializationOptions": options,
                "capabilities": {
                    "general": {"positionEncodings": ["utf-16"]},
                    "workspace": {"configuration": true, "workspaceFolders": true},
                    "textDocument": {"definition": {"linkSupport": true}},
                    "experimental": {"serverStatusNotification": true},
                },
            }),
        )?;
        server.notify("initialized", json!({}))?;
        Ok(server)
    }

    fn alive(&self) -> bool {
        matches!(self.child.lock().unwrap().try_wait(), Ok(None))
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        send(&self.stdin, &json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel();
        self.answers.lock().unwrap().insert(id, sender);
        send(&self.stdin, &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let answer = receiver.recv_timeout(ANSWER);
        self.answers.lock().unwrap().remove(&id);
        answer.unwrap_or_else(|error| Err(format!("{method} : {error}")))
    }

    fn definition(&self, path: &Path, text: &str, line: u32, column: u32) -> Result<Vec<Location>, String> {
        let uri = uri(path);
        self.sync(path, &uri, text)?;
        let (ready, changed) = &*self.ready;
        drop(changed.wait_timeout_while(ready.lock().unwrap(), READY, |ready| !*ready).unwrap());
        let params = json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": column}});
        // « Content modified » : le serveur relisait le projet, on redemande.
        let mut tries = 0;
        let answer = loop {
            match self.request("textDocument/definition", params.clone()) {
                Err(error) if error.contains("content modified") && tries < 5 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(300));
                }
                answer => break answer?,
            }
        };
        Ok(locations(&answer))
    }

    fn sync(&self, path: &Path, uri: &str, text: &str) -> Result<(), String> {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        let print = hasher.finish();
        let mut documents = self.documents.lock().unwrap();
        match documents.get_mut(path) {
            Some((_, known)) if *known == print => Ok(()),
            Some((version, known)) => {
                *version += 1;
                *known = print;
                self.notify(
                    "textDocument/didChange",
                    json!({"textDocument": {"uri": uri, "version": version}, "contentChanges": [{"text": text}]}),
                )
            }
            None => {
                documents.insert(path.to_path_buf(), (1, print));
                self.notify(
                    "textDocument/didOpen",
                    json!({"textDocument": {"uri": uri, "languageId": language_id(path), "version": 1, "text": text}}),
                )
            }
        }
    }
}

fn listen(
    mut stdout: impl std::io::BufRead,
    stdin: &Mutex<ChildStdin>,
    answers: &Answers,
    ready: &(Mutex<bool>, Condvar),
    options: &Value,
) {
    while let Some(message) = read(&mut stdout) {
        let method = message["method"].as_str();
        match (message.get("id"), method) {
            (Some(id), Some(method)) => {
                // Une question du serveur : il attend toujours une réponse.
                let result = if method == "workspace/configuration" {
                    let count = message["params"]["items"].as_array().map_or(1, Vec::len);
                    Value::Array(vec![options.clone(); count])
                } else {
                    Value::Null
                };
                let _ = send(stdin, &json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            (Some(id), None) => {
                let sender = id.as_i64().and_then(|id| answers.lock().unwrap().remove(&id));
                if let Some(sender) = sender {
                    let _ = sender.send(match message.get("error") {
                        Some(error) => Err(error["message"].as_str().unwrap_or("LSP").to_owned()),
                        None => Ok(message["result"].clone()),
                    });
                }
            }
            (None, Some("experimental/serverStatus")) if message["params"]["quiescent"] == true => {
                *ready.0.lock().unwrap() = true;
                ready.1.notify_all();
            }
            _ => {}
        }
    }
    // Le serveur est parti : personne ne doit l'attendre plus longtemps.
    answers.lock().unwrap().clear();
    *ready.0.lock().unwrap() = true;
    ready.1.notify_all();
}

fn read(stdout: &mut impl std::io::BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if stdout.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length?];
    stdout.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// `Location`, `Location[]` ou `LocationLink[]`, selon le serveur.
fn locations(answer: &Value) -> Vec<Location> {
    let one = |value: &Value| {
        let (uri, range) = match value["targetUri"].as_str() {
            Some(uri) => (uri, &value["targetSelectionRange"]),
            None => (value["uri"].as_str()?, &value["range"]),
        };
        Some(Location {
            path: path(uri)?,
            line: range["start"]["line"].as_u64()? as u32,
            column: range["start"]["character"].as_u64()? as u32,
        })
    };
    match answer {
        Value::Array(list) => list.iter().filter_map(one).collect(),
        other => one(other).into_iter().collect(),
    }
}

/// `file://…`, avec tout caractère inhabituel encodé.
pub fn uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(byte) {
            uri.push(*byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

pub fn path(uri: &str) -> Option<PathBuf> {
    let text = uri.strip_prefix("file://")?.as_bytes();
    let mut bytes = Vec::with_capacity(text.len());
    let mut ix = 0;
    while ix < text.len() {
        let code = (text[ix] == b'%')
            .then(|| text.get(ix + 1..ix + 3))
            .flatten()
            .and_then(|code| u8::from_str_radix(std::str::from_utf8(code).ok()?, 16).ok());
        bytes.push(code.unwrap_or(text[ix]));
        ix += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8(bytes).ok().map(PathBuf::from)
}

/// La colonne UTF-16 d'un octet dans une ligne.
pub fn utf16_column(line: &str, offset: usize) -> u32 {
    line.char_indices().take_while(|(at, _)| *at < offset).map(|(_, character)| character.len_utf16() as u32).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_survive_a_round_trip() {
        let original = Path::new("/a b/é/[id].tsx");
        assert_eq!(uri(original), "file:///a%20b/%C3%A9/%5Bid%5D.tsx");
        assert_eq!(path(&uri(original)).unwrap(), original);
        assert_eq!(path("untitled:x"), None);
    }

    #[test]
    fn columns_are_counted_in_utf16() {
        assert_eq!(utf16_column("é𝄞x", 0), 0);
        assert_eq!(utf16_column("é𝄞x", 2), 1);
        assert_eq!(utf16_column("é𝄞x", 6), 3);
    }

    #[test]
    fn every_shape_of_answer_is_read() {
        let range = json!({"start": {"line": 3, "character": 4}, "end": {"line": 3, "character": 9}});
        let expected = vec![Location { path: "/r/a.rs".into(), line: 3, column: 4 }];
        assert_eq!(locations(&json!({"uri": "file:///r/a.rs", "range": range})), expected);
        assert_eq!(locations(&json!([{"uri": "file:///r/a.rs", "range": range}])), expected);
        assert_eq!(locations(&json!([{"targetUri": "file:///r/a.rs", "targetSelectionRange": range}])), expected);
        assert!(locations(&Value::Null).is_empty());
    }

    /// Un faux serveur : il pose une question, annonce qu'il est prêt, puis répond.
    const FAKE: &str = r#"
        use strict; $| = 1; binmode STDIN; binmode STDOUT;
        sub say_ { my $b = shift; print "Content-Length: " . length($b) . "\r\n\r\n" . $b; }
        while (1) {
            my $n = 0;
            while (my $l = <STDIN>) { $l =~ s/\r\n$//; last if $l eq ""; $n = $1 if $l =~ /Content-Length: (\d+)/i; }
            last unless $n; read(STDIN, my $b, $n);
            my ($id) = $b =~ /"id":(\d+)/;
            if ($b =~ /"method":"initialize"/) { say_(qq({"jsonrpc":"2.0","id":$id,"result":{}})); }
            elsif ($b =~ /"method":"initialized"/) {
                say_(q({"jsonrpc":"2.0","id":900,"method":"workspace/configuration","params":{"items":[{},{}]}}));
            }
            elsif ($b =~ /"id":900/) {
                exit 1 unless $b =~ /"result":\[\{.*\},\{.*\}\]/;
                say_(q({"jsonrpc":"2.0","method":"experimental/serverStatus","params":{"quiescent":true}}));
            }
            elsif ($b =~ /"method":"textDocument\/definition"/) {
                my ($line) = $b =~ /"line":(\d+)/;
                say_(qq({"jsonrpc":"2.0","id":$id,"result":[{"uri":"file:///r/b%20c.rs","range":{"start":{"line":$line,"character":2},"end":{"line":$line,"character":5}}}]}));
            }
        }
    "#;

    #[test]
    fn a_definition_waits_for_the_server_to_be_ready() {
        let (_, _, options) = program(Language::Rust);
        let server = Server::start(Path::new("/usr/bin/perl"), &["-e", FAKE], options, Path::new("/tmp")).unwrap();
        for line in [7, 8] {
            let found = server.definition(Path::new("/r/a.rs"), &format!("é {line}"), line, 1).unwrap();
            assert_eq!(found, [Location { path: "/r/b c.rs".into(), line, column: 2 }]);
        }
        assert_eq!(server.documents.lock().unwrap()[Path::new("/r/a.rs")].0, 2);
    }

    #[test]
    fn a_server_that_stops_at_once_is_an_error() {
        assert!(Server::start(Path::new("/usr/bin/false"), &[], json!({}), Path::new("/tmp")).is_err());
    }
}
