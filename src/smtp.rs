use serde::{Deserialize, Serialize};
use serde_repr::Deserialize_repr;
use std::collections::HashMap;
use std::error::Error;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use lettre::message::{Attachment, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};

use crate::util::PLACEHOLDERS;

#[derive(Deserialize_repr, Debug)]
#[repr(u8)]
enum TlsType {
    No = 0,       // No TLS
    Tls = 1,      // Implicit TLS
    StartTls = 2, // Explicit TLS
}

#[derive(Deserialize, Debug)]
struct Connection {
    hostname: String, // Relay hostname
    port: u16,        // Port to attempt connection to (no default, up to Codesys/client)
    tls: TlsType,
    username: String,
    password: String,
    timeout: Option<u64>,
}

#[derive(Deserialize, Debug)]
struct AttachmentData {
    path: PathBuf,
    mimetype: Option<String>,
}
#[derive(Deserialize, Debug)]
struct InlineAttachmentData {
    id: String,
    //#[serde(flatten)]
    attachment: AttachmentData,
}
#[derive(Deserialize, Debug)]
struct Body {
    content: String,
    mimetype: Option<String>,
    #[serde(rename = "inline", default)]
    attachments: Vec<InlineAttachmentData>,
}

#[derive(Deserialize, Debug)]
struct Mail {
    from_alias: Option<String>,
    from_address: String,
    to: Vec<String>,
    subject: String,
    #[serde(rename = "body")]
    bodies: Vec<Body>,
    #[serde(rename = "attachment", default)]
    attachments: Vec<AttachmentData>, // Array of attachments
}

#[derive(Serialize, Debug)]
#[serde(rename = "Result")]
enum SmtpResult {
    Success,
    Error(SmtpErrorRepr),
}

#[derive(Serialize, Debug)]
//#[serde(flatten)]
struct SmtpErrorRepr {
    code: u32,
    smtp: Option<u32>,
    detail: Option<String>,
}
// Cast SmtpError to SmtpErrorRepr
impl From<SmtpError> for SmtpErrorRepr {
    fn from(e: SmtpError) -> Self {
        let code = match e {
            SmtpError::InvalidAttachmentPath => 2,
            SmtpError::InvalidAttachmentMimetype => 4,
            SmtpError::InvalidFromAddress => 6,
            SmtpError::InvalidToAddress => 8,
            SmtpError::InvalidConnectionData => 10,
            SmtpError::UnreadableAttachmentFile => 12,
            SmtpError::SyntaxError => 14,
            SmtpError::InvalidBodyMimetype => 16,
            #[expect(clippy::bool_to_int_with_if)]
            SmtpError::Lettre(ref e) => {
                128 + if e.is_transient()         { 64 } else { 0 }
                    + if e.is_permanent()         { 32 } else { 0 }
                    + if e.is_response()          { 16 } else { 0 }
                    + if e.is_client()             { 8 } else { 0 }
                    + if e.is_timeout()            { 4 } else { 0 }
                    + if e.is_tls()                { 2 } else { 0 }
                    + if e.is_transport_shutdown() { 1 } else { 0 }
            }
        } + SMTP_ERROR_CODE_BASE;
        let smtp = match e {
            SmtpError::Lettre(ref e) => e
                .status()
                .map(|c| (c.severity as u32) * 100 + (c.category as u32) * 10 + (c.detail as u32)),
            _ => None,
        };
        let detail = match e {
            SmtpError::Lettre(e) => e.source().map(std::string::ToString::to_string),
            _ => None,
        };
        Self { code, smtp, detail }
    }
}

#[derive(Debug)]
enum SmtpError {
    Lettre(lettre::transport::smtp::Error),
    InvalidAttachmentPath,
    InvalidAttachmentMimetype,
    InvalidFromAddress,
    InvalidToAddress,
    InvalidConnectionData,
    UnreadableAttachmentFile,
    SyntaxError,
    InvalidBodyMimetype,
    //IOError,
}
const SMTP_ERROR_CODE_BASE: u32 = 0;
/*impl Serialize for SmtpError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::ser::Serializer,
    {
        match self {
            SmtpError::Lettre(e) => {
                let code =                        128.0                +
                    if e.is_response()           { 64.0 } else { 0.0 } +
                    if e.is_client()             { 32.0 } else { 0.0 } +
                    if e.is_transient()          { 16.0 } else { 0.0 } +
                    if e.is_permanent()          {  8.0 } else { 0.0 } +
                    if e.is_timeout()            {  4.0 } else { 0.0 } +
                    if e.is_tls()                {  2.0 } else { 0.0 } +
                    if e.is_transport_shutdown() {  1.0 } else { 0.0 } +
                    match e.status() {
                        Some(c) => ((c.severity as u16) * 100 + (c.category as u16) * 10 + (c.detail as u16) ) as f64 / 1000.0,
                        None => 0.0,
                    };

                serializer.serialize_f64(SMTP_ERROR_CODE_BASE as f64 + code)
            }
            SmtpError::InvalidAttachmentPath => {
                serializer.serialize_u32(SMTP_ERROR_CODE_BASE + 1)
            }
            SmtpError::InvalidAttachmentMimetype => {
                serializer.serialize_u32(SMTP_ERROR_CODE_BASE + 2)
            }
            SmtpError::InvalidFromAddress => serializer.serialize_u32(SMTP_ERROR_CODE_BASE + 3),
            SmtpError::InvalidToAddress => serializer.serialize_u32(SMTP_ERROR_CODE_BASE + 4),
            SmtpError::InvalidConnectionData => {
                serializer.serialize_u32(SMTP_ERROR_CODE_BASE + 5)
            }
            SmtpError::UnreadableAttachmentFile => {
                serializer.serialize_u32(SMTP_ERROR_CODE_BASE + 6)
            }
            SmtpError::SyntaxError => {
                serializer.serialize_u32(SMTP_ERROR_CODE_BASE + 7)
            }
            SmtpError::InvalidBodyMimetype => {
                serializer.serialize_u32(SMTP_ERROR_CODE_BASE + 8)
            }
        }
    }
}*/

fn fatal_error(mut stream: &UnixStream, res: &SmtpResult) {
    // Reasoning for ignoring these errors: we're quitting anyway, nothing more we can do
    let _ = serde_xml_rs::ser::to_writer(&mut stream, &res);
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

pub fn client(mut stream: UnixStream) {
    let command: Connection =
        if let Ok(m) = serde_xml_rs::de::from_reader::<Connection, &mut UnixStream>(&mut stream) {
            m
        } else {
            fatal_error(
                &stream,
                &SmtpResult::Error(SmtpError::InvalidConnectionData.into()),
            );
            return;
        };

    let mailer = match command.tls {
        TlsType::No => Ok(SmtpTransport::builder_dangerous(&command.hostname)),
        TlsType::Tls => SmtpTransport::relay(&command.hostname),
        TlsType::StartTls => SmtpTransport::starttls_relay(&command.hostname),
    };

    let mailer = match mailer {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e:?}");
            fatal_error(&stream, &SmtpResult::Error(SmtpError::Lettre(e).into()));
            return;
        }
    };

    let credentials = Credentials::new(command.username, command.password);
    let mailer = mailer
        .credentials(credentials)
        .timeout(command.timeout.map(std::time::Duration::from_millis))
        .port(command.port)
        .build();

    if let Err(e) = mailer.test_connection() {
        eprintln!("{e:?}");
        fatal_error(&stream, &SmtpResult::Error(SmtpError::Lettre(e).into()));
        mailer.shutdown();
        return;
    }

    if let Err(e) = serde_xml_rs::ser::to_writer(&mut stream, &SmtpResult::Success) {
        eprintln!("{e:?}");
        mailer.shutdown();
        return;
    }

    loop {
        let email_data: Mail =
            match serde_xml_rs::de::from_reader::<Mail, &mut UnixStream>(&mut stream) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("{e:?}");
                    let _ = serde_xml_rs::ser::to_writer(
                        &mut stream,
                        &SmtpResult::Error(SmtpError::SyntaxError.into()),
                    );
                    mailer.shutdown();
                    return;
                }
            };
        let res = send_email(&mailer, email_data);
        let Ok(()) = serde_xml_rs::ser::to_writer(&mut stream, &res) else {
            break;
        };
    }
}

fn send_email(mailer: &SmtpTransport, mail: Mail) -> SmtpResult {
    let Ok(from_address) = mail.from_address.parse() else {
        return SmtpResult::Error(SmtpError::InvalidFromAddress.into());
    };
    let from = lettre::message::Mailbox::new(mail.from_alias, from_address);
    //let Ok(to) = mail.to.parse() else {
    //    return SmtpResult::Error(SmtpError::InvalidToAddress);
    //};
    let mut email_builder = Message::builder().from(from);

    for a in &mail.to {
        let Ok(to) = a.parse() else {
            return SmtpResult::Error(SmtpError::InvalidToAddress.into());
        };
        email_builder = email_builder.to(to);
    }

    email_builder = email_builder.subject(mail.subject);
    let mut bodies = MultiPart::alternative().build();

    for body in &mail.bodies {
        let Ok(mimetype) = body
            .mimetype
            .clone()
            .unwrap_or("text/plain".to_owned())
            .parse()
        else {
            return SmtpResult::Error(SmtpError::InvalidBodyMimetype.into());
        };
        let mut body_multipart = MultiPart::related().singlepart(
            SinglePart::builder()
                .content_type(mimetype)
                .body(body.content.clone()),
        );
        for attachment in &body.attachments {
            let (_name, attachment_body) = match fetch_attachment(&attachment.attachment) {
                Ok((name, b)) => (name, b),
                Err(e) => return SmtpResult::Error(e.into()),
            };
            let Ok(mimetype) = attachment
                .attachment
                .mimetype
                .clone()
                .unwrap_or("application/octet-stream".to_owned())
                .parse()
            else {
                return SmtpResult::Error(SmtpError::InvalidAttachmentMimetype.into());
            };
            body_multipart = body_multipart.singlepart(
                Attachment::new_inline(attachment.id.clone()).body(attachment_body, mimetype),
            );
        }

        bodies = bodies.multipart(body_multipart);
    }

    let mut content = MultiPart::mixed().multipart(bodies);

    for a in &mail.attachments {
        let Ok(mimetype) = a
            .mimetype
            .clone()
            .unwrap_or("application/octet-stream".to_owned())
            .parse()
        else {
            return SmtpResult::Error(SmtpError::InvalidAttachmentMimetype.into());
        };
        let (attachment_name, attachment_body) = match fetch_attachment(a) {
            Ok((a, b)) => (a, b),
            Err(e) => return SmtpResult::Error(e.into()),
        };
        let attachment = Attachment::new(attachment_name).body(attachment_body, mimetype);
        content = content.singlepart(attachment);
    }
    let email = email_builder.multipart(content).unwrap(); // TODO: ununwrap

    let res = mailer.send(&email);
    match res {
        Ok(_) => SmtpResult::Success,
        Err(e) => {
            eprintln!("{e:?}");
            SmtpResult::Error(SmtpError::Lettre(e).into())
        }
    }
}

fn fetch_attachment(a: &AttachmentData) -> Result<(String, Vec<u8>), SmtpError> {
    let path = codesys_path(&a.path)?;

    let Ok(filebody) = std::fs::read(&path) else {
        return Err(SmtpError::UnreadableAttachmentFile);
    };
    Ok((
        path.file_name().unwrap().to_string_lossy().to_string(),
        filebody,
    ))
}

fn sub_path_placeholders(
    path: &Path,
    paths: &HashMap<&String, &Path>,
) -> Result<PathBuf, SmtpError> {
    let Some(first) = path.components().next() else {
        return Err(SmtpError::InvalidAttachmentPath);
    };

    if let std::path::Component::Normal(f) = first
        && let Some((_placeholder_id, placeholder_path)) = paths.iter().find(|(k, _v)| ****k == *f)
    {
        // TODO: fix this mess
        let stripped_path = path.strip_prefix(first).unwrap();
        let new_path = placeholder_path.join(stripped_path);
        return Ok(new_path.clone());
    }

    Ok(path.to_owned())
}

fn codesys_path(path: &Path) -> Result<PathBuf, SmtpError> {
    let base_path = Path::new("/var/opt/codesys/PlcLogic/");
    let mut paths = PLACEHOLDERS
        .get()
        .unwrap()
        .iter()
        .map(|(k, v)| (k, Path::new(v)))
        .collect::<HashMap<_, _>>();
    let empty_string = &String::new();
    paths.insert(empty_string, base_path);

    let buf = sub_path_placeholders(path, &paths)?;
    let path = &buf;

    let complete_path = base_path.join(path);

    let Ok(true_path) = complete_path.canonicalize() else {
        return Err(SmtpError::InvalidAttachmentPath);
    };
    if !paths.values().any(|p| true_path.starts_with(p)) {
        return Err(SmtpError::InvalidAttachmentPath);
    }
    if !complete_path.is_file() {
        return Err(SmtpError::InvalidAttachmentPath);
    }

    Ok(true_path)
}
