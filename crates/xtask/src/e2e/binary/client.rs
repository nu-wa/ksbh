//! A small HTTP client for the tests, and the upstream KSBH proxies to.

use ::std::time::Duration;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};

pub struct Response {
    pub status: u16,
    pub body: String,
    pub location: Option<String>,
    /// The `name=value` parts of the cookies the response set, ready to send back. Cookies the
    /// response cleared are left out.
    pub cookie: Option<String>,
}

pub struct Client {
    http: reqwest::Client,
    base: String,
}

impl Client {
    pub fn new(port: u16) -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(10))
                .build()?,
            base: format!("http://127.0.0.1:{port}"),
        })
    }

    pub async fn get(
        &self,
        host: &str,
        address: &str,
        path: &str,
        cookie: Option<&str>,
    ) -> anyhow::Result<Response> {
        let mut request = self
            .http
            .get(format!("{}{path}", self.base))
            .header("host", host)
            .header("x-forwarded-for", address);
        if let Some(cookie) = cookie {
            request = request.header("cookie", cookie);
        }
        let response = request.send().await?;
        let header = |name: &str| {
            let value = response.headers().get(name)?.to_str().ok()?;
            Some(value.to_string())
        };
        let status = response.status().as_u16();
        let location = header("location");
        let cookies: Vec<&str> = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|value| value.to_str().ok()?.split(';').next())
            .filter(|pair| !pair.ends_with('='))
            .collect();
        let cookie = (!cookies.is_empty()).then(|| cookies.join("; "));

        Ok(Response {
            status,
            location,
            cookie,
            body: response.text().await?,
        })
    }
}

/// Answers 404 for paths under `/missing`, waits 150 ms for `/slow`, and 200 otherwise. The body
/// names the request target it received, and the `Cookie` header if there was one.
pub async fn serve_upstream(port: u16) -> anyhow::Result<JoinHandle<()>> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    Ok(tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0u8; 8192];
                // The tests only send GETs without a body, one at a time per connection.
                while let Ok(read @ 1..) = stream.read(&mut buffer).await {
                    #[expect(
                        clippy::indexing_slicing,
                        reason = "read returns at most the buffer length"
                    )]
                    let request = &buffer[..read];
                    if request.starts_with(b"GET /slow") {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                    let status = if request.starts_with(b"GET /missing") {
                        "404 Not Found"
                    } else {
                        "200 OK"
                    };
                    let text = String::from_utf8_lossy(request);
                    let cookies = text
                        .lines()
                        .find(|line| line.to_ascii_lowercase().starts_with("cookie:"))
                        .unwrap_or_default();
                    let set_cookies = match request.starts_with(b"GET /plant") {
                        true => "set-cookie: ksbh=planted; Path=/\r\nset-cookie: app=kept\r\n",
                        false => "",
                    };
                    let body = format!(
                        "target={} {cookies}",
                        text.split(' ').nth(1).unwrap_or_default()
                    );
                    let response = format!(
                        "HTTP/1.1 {status}\r\n{set_cookies}content-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    if stream.write_all(response.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
        }
    }))
}
