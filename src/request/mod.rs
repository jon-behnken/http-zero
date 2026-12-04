use std::collections::HashMap;
use std::io::BufRead;
use std::str::{FromStr, from_utf8};

use crate::response::http_status_code::HttpStatusCode;

pub mod http_method;
mod request_error;

use http_method::HttpMethod;
use request_error::RequestError;

#[derive(Clone, Debug, PartialEq)]
pub struct Headers {
    pub accept: Option<String>,
    pub authorization: Option<String>,
    pub content_length: Option<u64>,
    pub content_type: Option<String>,
    pub host: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Request {
    request_target: String,
    headers: Headers,
    method: HttpMethod,
    body: Vec<u8>,
}

const MAX_BODY_SIZE: u64 = 10 * 1024 * 1024; // 10 MB

/*
    Compile-time check to ensure MAX_BODY_SIZE can never
    be set to exceed the underlying architecture's storage capacity
*/
const _: () = assert!(MAX_BODY_SIZE < usize::MAX as u64);

#[allow(unused)]
impl Request {
    pub fn request_target(&self) -> &str {
        &self.request_target
    }

    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    pub fn method(&self) -> &HttpMethod {
        &self.method
    }

    pub fn body(&self) -> &Vec<u8> {
        &self.body
    }

    fn new(buffered_reader: &mut dyn BufRead) -> Result<Request, RequestError> {
        // Stores all bytes that belong to the header
        let mut headers_buffer: Vec<u8> = vec![];

        // Stores any bytes that are read beyond the HTTP_HEADER_TERMINATOR
        let mut body_buffer: Vec<u8> = vec![];

        let mut headers_read = false;

        while !headers_read {
            let mut buf = vec![];
            // Read headers line-by-line stopping at each iteration at the new line character
            match buffered_reader.read_until(b'\n', &mut buf) {
                Err(e) => {
                    println!("Error reading into buffer: {:?}", e);
                    return Err(RequestError {
                        status_code: HttpStatusCode::InternalServerError,
                    });
                }
                Ok(bytes_read) => {
                    if bytes_read == 0 {
                        return Err(RequestError {
                            status_code: HttpStatusCode::BadRequest,
                        });
                    }

                    if buf == b"\r\n" {
                        headers_read = true;
                    } else {
                        headers_buffer.extend(buf);
                    }
                }
            }
        }

        let mut headers: HashMap<String, String> = HashMap::new();
        let mut header_key: Vec<u8> = vec![];
        let mut header_value: Vec<u8> = vec![];

        let mut reading_http_request_line = true;
        let mut request_line_delimiter_count: usize = 0;

        // Advance to the next key-value pair in headers
        let mut write_to_header_value = false;

        let mut method: Vec<u8> = vec![];
        let mut request_target: Vec<u8> = vec![];
        let mut version: Vec<u8> = vec![];

        let mut i: usize = 0;
        while i < headers_buffer.len() {
            let advance_pointer = &headers_buffer[i..i + 2] == b"\r\n";

            // A proper request line has two delimiter space characters
            if reading_http_request_line && request_line_delimiter_count > 2 {
                return Err(RequestError {
                    status_code: HttpStatusCode::BadRequest,
                });
            }

            // Finished reading request line
            if advance_pointer && reading_http_request_line {
                reading_http_request_line = false;
                i += 2;
                continue;
            }

            if reading_http_request_line {
                let record_http_method = request_line_delimiter_count == 0;
                let record_request_target = request_line_delimiter_count == 1;
                let record_http_version = request_line_delimiter_count == 2;

                if headers_buffer[i] == b' ' {
                    request_line_delimiter_count += 1;
                    i += 1;
                    continue;
                }
                if record_http_method {
                    method.push(headers_buffer[i]);
                    i += 1;
                    continue;
                };

                if record_request_target {
                    request_target.push(headers_buffer[i]);
                    i += 1;
                    continue;
                }

                if record_http_version {
                    version.push(headers_buffer[i]);
                    i += 1;
                    continue;
                }
            }

            // Transition to writing the header's value
            // Skip 2 bytes to exclude ': '
            if &headers_buffer[i..i + 2] == b": " {
                write_to_header_value = true;
                i += 2;
                continue;
            }

            // Insert current header key and value
            // Clear the buffer variables
            // Skip 2 bytes to exclude '\r\n'
            if advance_pointer {
                headers.insert(
                    String::from_utf8(header_key.clone().to_ascii_lowercase())?,
                    String::from_utf8(header_value.clone())?,
                );

                header_key.clear();
                header_value.clear();
                write_to_header_value = false;
                i += 2;
                continue;
            }

            if write_to_header_value {
                header_value.push(headers_buffer[i]);
            } else {
                header_key.push(headers_buffer[i]);
            }

            i += 1;
        }

        let method = HttpMethod::from_str(from_utf8(&method)?)?;
        let content_length: Result<Option<u64>, RequestError> =
            match headers.remove("content-length") {
                Some(c) => match c.parse::<u64>() {
                    Ok(c) => Ok(Some(c)),
                    Err(e) => Err(RequestError {
                        status_code: HttpStatusCode::BadRequest,
                    }),
                },
                None => {
                    if method.length_required() {
                        return Err(RequestError {
                            status_code: HttpStatusCode::LengthRequired,
                        });
                    };
                    Ok(None)
                }
            };

        if let Ok(Some(content_length)) = content_length {
            if content_length > MAX_BODY_SIZE {
                return Err(RequestError {
                    status_code: HttpStatusCode::ContentTooLarge,
                });
            }
        }

        let headers = Headers {
            authorization: headers.remove("authorization"),
            content_length: content_length?,
            content_type: headers.remove("content-type"),
            accept: headers.remove("accept"),
            host: headers.remove("host"),
            user_agent: headers.remove("user-agent"),
        };

        Ok(Request {
            request_target: String::from_utf8(request_target)?,
            headers,
            method,
            body: body_buffer,
        })
    }

    pub fn consume(buffered_reader: &mut dyn BufRead) -> Result<Self, RequestError> {
        match Request::new(buffered_reader) {
            Err(e) => Err(e),
            Ok(mut request) => {
                let declared_total_bytes: usize;
                if let Some(content_length) = request.headers.content_length {
                    declared_total_bytes =
                        usize::try_from(content_length).map_err(|_| RequestError {
                            status_code: HttpStatusCode::BadRequest,
                        })?
                } else {
                    return Ok(request);
                };

                let mut total_bytes_read: usize = request.body.len();
                while total_bytes_read < declared_total_bytes {
                    let mut buf: [u8; 512] = [0; 512];
                    match buffered_reader.read(&mut buf) {
                        Err(e) => {
                            return Err(RequestError {
                                status_code: HttpStatusCode::InternalServerError,
                            });
                        }
                        Ok(bytes_read) => {
                            if bytes_read == 0 {
                                return Err(RequestError {
                                    status_code: HttpStatusCode::BadRequest,
                                });
                            }
                            let bytes = &buf[0..bytes_read];
                            println!("{:#?}", bytes);
                            request.body.extend(bytes);
                            total_bytes_read += bytes_read;
                        }
                    }
                }
                Ok(request)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        assert_eq,
        io::{BufReader, Read},
    };

    use crate::request::tests::fixtures::BAD_REQUEST_ERROR;

    use super::*;

    mod fixtures {
        use super::*;

        pub const BAD_REQUEST_ERROR: RequestError = RequestError {
            status_code: HttpStatusCode::BadRequest,
        };

        pub fn create_headers(
            http_method: HttpMethod,
            content_length_override: Option<u64>,
        ) -> String {
            let accept = "text/html,application/xhtml+xml,application/xml;q=0.9,/;q=0.8";
            let authorization = "Basic dXNlcjpwYXNz";

            let mut content_length = 0u64;

            if let Some(content_length_override) = content_length_override {
                content_length = content_length_override;
            };

            let content_type = "text/html";
            let host = "example.com";
            let user_agent = "ExampleBrowser/1.0";

            let mut headers: String = format!(
                "{} /path?foo=bar HTTP/1.1\r\n\
                Host: {}\r\n\
                Accept: {}\r\n\
                Authorization: {}\r\n\
                Content-Length: {}\r\n\
                Content-Type: {}\r\n\
                User-Agent: {}",
                http_method, host, accept, authorization, content_length, content_type, user_agent,
            );

            headers.push_str("\r\n\r\n");
            headers
        }

        pub fn create_stream(headers: &String, mut body: Option<String>) -> String {
            if body.is_none() {
                body = Some(String::from("BODY_FIXTURE"));
            }
            return format!("{}{}", headers, body.unwrap());
        }
    }

    #[test]
    fn it_parses_request_line() {
        let headers = fixtures::create_headers(HttpMethod::Get, None);
        let stream = fixtures::create_stream(&headers, None);
        let request = Request::consume(&mut stream.as_bytes()).unwrap();
        assert_eq!(request.method, HttpMethod::Get);
        assert_eq!(request.request_target, "/path?foo=bar");
    }

    #[test]
    fn it_handles_malformed_request_line() {
        let body = String::from("");
        let headers: String = String::from("POST   /path?foo=bar HTTP/1.1\r\n\r\n");
        let stream = fixtures::create_stream(&headers, Some(body.clone()));
        assert_eq!(
            Request::consume(&mut stream.as_bytes()),
            Err(BAD_REQUEST_ERROR)
        )
    }

    #[test]
    fn it_handles_invalid_byte_in_request_line() {
        let mut headers: &[u8] = b"GET/\xE3 /path?foo=bar HTTP/1.1\r\n\
                host: example.com\r\n\
                content-length: 0\r\n\
                user-agent: ExampleBrowser/1.0\r\n\r\n";
        assert_eq!(Request::consume(&mut headers), Err(BAD_REQUEST_ERROR));
    }

    #[test]
    fn it_handles_method_not_implemented() {
        let headers: String = String::from("NOTIMPLEMENTED /path?foo=bar HTTP/1.1\r\n\r\n");
        let stream = fixtures::create_stream(&headers, None);
        let error = RequestError {
            status_code: HttpStatusCode::NotImplemented,
        };
        assert_eq!(Request::consume(&mut stream.as_bytes()), Err(error))
    }

    #[test]
    fn it_parses_header_fields() {
        let headers = fixtures::create_headers(HttpMethod::Get, None);
        let stream = fixtures::create_stream(&headers, None);

        let request = Request::consume(&mut stream.as_bytes()).unwrap();
        let headers = request.headers;

        assert_eq!(headers.host.unwrap(), "example.com");
        assert_eq!(
            headers.accept.unwrap(),
            "text/html,application/xhtml+xml,application/xml;q=0.9,/;q=0.8"
        );
        assert_eq!(headers.user_agent.unwrap(), "ExampleBrowser/1.0");
        assert_eq!(headers.authorization.unwrap(), "Basic dXNlcjpwYXNz");
    }

    #[test]
    fn it_parses_lowercase_header_fields() {
        let headers = "GET /path?foo=bar HTTP/1.1\r\n\
                host: example.com\r\n\
                content-length: 0\r\n\
                user-agent: ExampleBrowser/1.0\r\n\r\n";

        let stream = fixtures::create_stream(&headers.to_string(), None);
        let request = Request::consume(&mut stream.as_bytes()).unwrap();
        let headers = request.headers;

        assert_eq!(headers.host.unwrap(), "example.com");
        assert_eq!(headers.user_agent.unwrap(), "ExampleBrowser/1.0");
        assert_eq!(headers.content_length.unwrap(), 0u64);
    }

    #[test]
    fn it_handles_invalid_byte_in_header() {
        let mut headers: &[u8] = b"GET /path?foo=bar HTTP/1.1\r\n\
                host: /\xE3ample.com\r\n\
                content-length: 0\r\n\
                user-agent: ExampleBrowser/1.0\r\n\r\n";
        assert_eq!(Request::consume(&mut headers), Err(BAD_REQUEST_ERROR));
    }

    #[test]
    fn it_handles_missing_header_terminator() {
        let mut headers = fixtures::create_headers(HttpMethod::Get, None);
        headers.replace_range(headers.len() - 2..headers.len(), "");
        let stream = fixtures::create_stream(&headers, None);
        assert_eq!(
            Request::consume(&mut stream.as_bytes()),
            Err(BAD_REQUEST_ERROR)
        )
    }

    #[test]
    fn it_parses_headers_split_across_refills() {
        let headers = fixtures::create_headers(HttpMethod::Get, None);
        let stream = format!("{}{}", headers, "NEXT_REQUEST");

        let mut buffered_reader = BufReader::with_capacity(1, stream.as_bytes());

        let request = Request::consume(&mut buffered_reader).unwrap();
        let headers = request.headers;
        let body = request.body;

        assert_eq!(request.method, HttpMethod::Get);
        assert_eq!(request.request_target, "/path?foo=bar");
        assert_eq!(headers.host.unwrap(), "example.com");
        assert_eq!(
            headers.accept.unwrap(),
            "text/html,application/xhtml+xml,application/xml;q=0.9,/;q=0.8"
        );
        assert_eq!(headers.user_agent.unwrap(), "ExampleBrowser/1.0");
        assert_eq!(headers.authorization.unwrap(), "Basic dXNlcjpwYXNz");

        assert_eq!(headers.content_length.unwrap(), 0);
        assert_eq!(body.len(), 0);

        let mut leftover = String::new();
        buffered_reader.read_to_string(&mut leftover).unwrap();
        assert_eq!(leftover, "NEXT_REQUEST");
    }

    #[test]
    fn it_handles_content_length_mismatch() {
        let body = String::from("");
        let headers = fixtures::create_headers(HttpMethod::Post, Some(512u64));
        let stream = fixtures::create_stream(&headers, Some(body.clone()));
        assert_eq!(
            Request::consume(&mut stream.as_bytes()),
            Err(BAD_REQUEST_ERROR)
        )
    }

    #[test]
    fn it_handles_content_length_type_mismatch() {
        let body = String::from("");
        let headers: String =
            String::from("POST /path?foo=bar HTTP/1.1\r\nContent-Length: abc\r\n\r\n");
        let stream = fixtures::create_stream(&headers, Some(body.clone()));
        assert_eq!(
            Request::consume(&mut stream.as_bytes()),
            Err(BAD_REQUEST_ERROR)
        )
    }

    #[test]

    fn it_handles_content_length_required() {
        let body = String::from("");
        let headers: String = String::from("POST /path?foo=bar HTTP/1.1\r\n\r\n");
        let stream = fixtures::create_stream(&headers, Some(body.clone()));
        let error = RequestError {
            status_code: HttpStatusCode::LengthRequired,
        };
        assert_eq!(Request::consume(&mut stream.as_bytes()), Err(error))
    }

    #[test]

    fn it_respects_content_length() {
        let body = String::from("NEXT_REQUEST");
        let headers = fixtures::create_headers(HttpMethod::Post, None);
        let stream = fixtures::create_stream(&headers, Some(body.clone()));
        let request = Request::consume(&mut stream.as_bytes()).unwrap();
        assert_eq!(request.body, vec![])
    }
}
