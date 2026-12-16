use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    env,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    time::Duration,
};

pub type Result<T> = std::result::Result<T, String>;

pub struct Sidecar(Child);

impl Drop for Sidecar {
    fn drop(&mut self) {
        // Let startGateway unregister itself and close its listeners.
        self.0.stdin.take();
        let _ = self.0.wait();
    }
}

#[derive(Clone)]
pub struct Api {
    pub origin: String,
    agent: ureq::Agent,
}

impl Api {
    fn launcher() -> Result<Command> {
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe.parent().ok_or("Missing executable directory")?;
        if dir.ends_with("Contents/MacOS") {
            let resources = dir.parent().unwrap().join("Resources");
            let mut cmd = Command::new(dir.join("node"));
            cmd.current_dir(&resources)
                .arg(resources.join("gateway.mjs"));
            cmd.env_remove("NODE_OPTIONS").env_remove("NODE_PATH");
            Ok(cmd)
        } else {
            let mut cmd = Command::new("node");
            cmd.current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["--import", "tsx", "gateway.mjs"]);
            Ok(cmd)
        }
    }
    pub fn connect() -> Result<(Self, Option<Sidecar>)> {
        let (origin, child) = if let Ok(origin) = env::var("OPENCODEX_GATEWAY") {
            (origin, None)
        } else {
            let mut child = Sidecar(
                Self::launcher()?
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("Cannot launch Node: {e}"))?,
            );
            let mut line = String::new();
            BufReader::new(child.0.stdout.take().unwrap())
                .read_line(&mut line)
                .map_err(|e| e.to_string())?;
            if line.is_empty() {
                return Err(
                    "Gateway exited during startup. Run bun install and bun canvas.".into(),
                );
            }
            (line.trim().to_owned(), Some(child))
        };
        let port = origin
            .trim_end_matches('/')
            .strip_prefix("http://127.0.0.1:")
            .and_then(|v| v.parse::<u16>().ok())
            .filter(|p| *p != 0)
            .ok_or("Expected OPENCODEX_GATEWAY=http://127.0.0.1:PORT")?;
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        Ok((
            Self {
                origin: format!("http://127.0.0.1:{port}"),
                agent,
            },
            child,
        ))
    }

    pub fn get<T: DeserializeOwned>(&self, path: &str, params: &[(&str, &str)]) -> Result<T> {
        let mut req = self.agent.get(format!("{}/api{path}", self.origin));
        for (key, value) in params {
            req = req.query(*key, *value);
        }
        decode(req.call())
    }

    pub fn pinned_session(&self, id: &str) -> Result<Option<Value>> {
        let response = self
            .agent
            .get(format!("{}/api/sessions/{id}", self.origin))
            .call()
            .map_err(|e| e.to_string())?;
        if response.status() == 404 {
            return Ok(None);
        }
        decode(Ok(response)).map(Some)
    }
    pub fn post(&self, path: &str, body: Value) -> Result<Value> {
        decode(
            self.agent
                .post(format!("{}/api{path}", self.origin))
                .send_json(body),
        )
    }
    pub fn page(&self, directory: &str, path: &str) -> Result<(String, Vec<u8>)> {
        let mut res = self
            .agent
            .get(format!("{}/api/workspace/page", self.origin))
            .query("directory", directory)
            .query("path", path)
            .call()
            .map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("Preview failed: {}", res.status()));
        }
        let mime = res
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        let data = res
            .body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| e.to_string())?;
        Ok((mime, data))
    }
    pub fn session_image(&self, id: &str, path: &str, limit: u64) -> Result<Vec<u8>> {
        let mut res = self
            .agent
            .get(format!("{}/api/sessions/{id}/image", self.origin))
            .query("path", path)
            .call()
            .map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(res.status().to_string());
        }
        res.body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|e| e.to_string())
    }
    pub fn media(&self, directory: &str, path: &str) -> Result<Vec<u8>> {
        let mut res = self
            .agent
            .get(format!("{}/api/workspace/media", self.origin))
            .query("directory", directory)
            .query("path", path)
            .call()
            .map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("Preview failed: {}", res.status()));
        }
        res.body_mut()
            .with_config()
            .limit(rune::PdfPreview::MAX_INPUT_BYTES as u64)
            .read_to_vec()
            .map_err(|e| e.to_string())
    }
    pub fn export(&self, id: &str, format: &str) -> Result<Vec<u8>> {
        let mut res = self
            .agent
            .get(format!("{}/api/sessions/{id}/export", self.origin))
            .query("format", format)
            .call()
            .map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("Export failed: {}", res.status()));
        }
        res.body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| e.to_string())
    }
    pub fn patch(&self, path: &str, body: Value) -> Result<Value> {
        decode(
            self.agent
                .patch(format!("{}/api{path}", self.origin))
                .send_json(body),
        )
    }
    pub fn put(&self, path: &str, body: Value) -> Result<Value> {
        decode(
            self.agent
                .put(format!("{}/api{path}", self.origin))
                .send_json(body),
        )
    }
    pub fn write_canvas(&self, path: &str, body: Value) -> Result<(bool, Value)> {
        let mut res = self
            .agent
            .put(format!("{}/api{path}", self.origin))
            .send_json(body)
            .map_err(|e| e.to_string())?;
        if res.status().as_u16() == 409 {
            return res
                .body_mut()
                .with_config()
                .limit(3 * 1024 * 1024)
                .read_json()
                .map(|value| (false, value))
                .map_err(|e| e.to_string());
        }
        decode(Ok(res)).map(|value| (true, value))
    }
    pub fn canvas_call(&self, path: &str, body: Value) -> Result<Value> {
        decode(
            self.agent
                .post(format!("{}/api{path}", self.origin))
                .config()
                .timeout_global(None)
                .build()
                .send_json(body),
        )
    }
    pub fn delete(&self, path: &str) -> Result<Value> {
        decode(
            self.agent
                .delete(format!("{}/api{path}", self.origin))
                .call(),
        )
    }
    pub fn save_file(&self, body: Value) -> Result<Value> {
        decode(
            self.agent
                .put(format!("{}/api/workspace/file", self.origin))
                .send_json(body),
        )
    }
}

fn decode<T: DeserializeOwned>(
    response: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<T> {
    let mut res = response.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        let error: Value = res.body_mut().read_json().map_err(|e| e.to_string())?;
        return Err(error["message"]
            .as_str()
            .unwrap_or("Gateway request failed")
            .to_owned());
    }
    res.body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_json()
        .map_err(|e| e.to_string())
}
