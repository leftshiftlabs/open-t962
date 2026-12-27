use crate::Request;

/// The start of an HTTP request.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Head<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub host: &'a str,
    pub origin: &'a str,
    pub content_type: &'a str,
    pub cookie: &'a str,
    pub api_key: &'a str,
    pub mcp_version: &'a str,
    pub mcp_method: &'a str,
    pub mcp_name: &'a str,
    pub length: Option<u32>,
    /// The client waits for a go-ahead before it sends the body.
    pub expects: bool,
}

impl<'a> Head<'a> {
    /// Reads everything before the empty line. Refuses what it can't place,
    /// since a body of unknown length would be read as another request.
    pub fn parse(b: &'a [u8]) -> Option<Self> {
        let mut lines = core::str::from_utf8(b).ok()?.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, target, version) = (first.next()?, first.next()?, first.next()?);
        if first.next().is_some() || !version.starts_with("HTTP/1.") || !target.starts_with('/') {
            return None;
        }
        let mut h = Head {
            method,
            path: target.split('?').next()?,
            ..Default::default()
        };
        for line in lines {
            let (name, value) = line.split_once(':')?;
            let value = value.trim();
            let is = |n: &str| name.eq_ignore_ascii_case(n);
            if is("host") {
                h.host = value
            } else if is("origin") {
                h.origin = value
            } else if is("content-type") {
                h.content_type = value
            } else if is("cookie") {
                h.cookie = value
            } else if is("x-api-key") {
                h.api_key = value
            } else if is("authorization") {
                // MCP clients usually send a password this way.
                if let Some((kind, key)) = value.split_once(' ')
                    && kind.eq_ignore_ascii_case("bearer")
                {
                    h.api_key = key.trim()
                }
            } else if is("mcp-protocol-version") {
                h.mcp_version = value
            } else if is("mcp-method") {
                h.mcp_method = value
            } else if is("mcp-name") {
                h.mcp_name = value
            } else if is("content-length") {
                let n = value.parse().ok()?;
                if h.length.replace(n).is_some_and(|old| old != n) {
                    return None;
                }
            } else if is("transfer-encoding") {
                return None;
            } else if is("expect") {
                h.expects = value.eq_ignore_ascii_case("100-continue")
            }
        }
        Some(h)
    }

    pub fn request(&self, body: &'a [u8]) -> Request<'a> {
        Request {
            method: self.method,
            path: self.path,
            host: self.host,
            origin: self.origin,
            content_type: self.content_type,
            cookie: self.cookie,
            api_key: self.api_key,
            mcp_version: self.mcp_version,
            mcp_method: self.mcp_method,
            mcp_name: self.mcp_name,
            body,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_browsers_and_curl_send() {
        let h = Head::parse(
            b"POST /api/v1/updates?x=1 HTTP/1.1\r\nHost: t962.local\r\ncontent-length: 70032\r\n\
              X-API-KEY: ABCD-2345-EFGH\r\nCookie: a=1; t962=XY\r\nOrigin: http://t962.local\r\n\
              Expect: 100-continue\r\nAccept: */*",
        )
        .unwrap();
        assert_eq!((h.method, h.path, h.host), ("POST", "/api/v1/updates", "t962.local"));
        assert_eq!((h.length, h.expects), (Some(70032), true));
        assert_eq!((h.api_key, h.cookie), ("ABCD-2345-EFGH", "a=1; t962=XY"));
    }

    #[test]
    fn refuses_requests_it_cannot_measure() {
        for bad in [
            &b""[..],
            b"GET /",
            b"GET / HTTP/2",
            b"GET http://x/ HTTP/1.1",
            b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked",
            b"POST / HTTP/1.1\r\nContent-Length: 5\r\nContent-Length: 6",
            b"POST / HTTP/1.1\r\nContent-Length: -1",
            b"GET / HTTP/1.1\r\nno colon",
            b"GET /\xff HTTP/1.1",
        ] {
            assert_eq!(Head::parse(bad), None, "{:?}", core::str::from_utf8(bad));
        }
    }
}
