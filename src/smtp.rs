use serde::{Deserialize, Serialize};
use serde_repr::Deserialize_repr;
use std::fs::File;
use std::io::prelude::*;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lettre::message::{Mailbox, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};

#[derive(Deserialize_repr, Debug)]
#[repr(u8)]
enum TlsType {
    No = 0, // No TLS
    Tls = 1, // Implicit TLS
    StartTls = 2, // Explicit TLS
}

#[derive(Deserialize, Debug)]
struct Connection {
    hostname: String, // Relay hostname
    port: u16, // Port to attempt connection to (no default, up to Codesys/client)
    tls: TlsType, 
    username: String,
    password: String,
    timeout: i32,
}
#[derive(Deserialize, Debug)]
struct Mail {
    from: Option<String>,
    to: String,
    subject: String,
//    attachments: Option<Vec<PathBuf>>, // Array of file paths to attach
    body: String, // Plaintext body
}

#[derive(Serialize, Debug)]
enum SmtpResult {
    Success,
    Error(SmtpError),
}

#[derive(Serialize, Debug)]
struct SmtpError {
    error: u8,
    smtp_code: Option<lettre::transport::smtp::response::Code>,
}

pub fn client(mut stream: UnixStream) {
    let command: Connection =
        match serde_xml_rs::de::from_reader::<Connection, &mut UnixStream>(&mut stream) {
            Ok(m) => m,
            Err(e) => {
                println!("{:?}", e);
                todo!();
            }
        };

    let mailer = match command.tls {
        TlsType::No => Ok(SmtpTransport::builder_dangerous(&command.hostname)),
        TlsType::Tls => SmtpTransport::relay(&command.hostname),
        TlsType::StartTls => SmtpTransport::starttls_relay(&command.hostname),
    };

    let mailer = match mailer {
        Ok(m) => m,
        Err(e) => todo!(),
    };

    let credentials = Credentials::new(command.username, command.password);
    let mailer = mailer.credentials(credentials)
        .timeout(if command.timeout < 0 {None} else {Some(std::time::Duration::from_millis(command.timeout.try_into().unwrap()))})
        .port(command.port)
        .build();

    loop {
        let email_data: Mail = match serde_xml_rs::de::from_reader::<Mail, &mut UnixStream>(&mut stream) {
            Ok(t) => t,
            Err(e) => {
                println!("{:?}", e);
                todo!()
            },
        };
        let res = send_email(&mailer, email_data);
        let Ok(()) = serde_xml_rs::ser::to_writer(&mut stream, &res) else {
            break;
        };
    }
}

fn send_email(mailer: &SmtpTransport, mail: Mail) -> SmtpResult {
    let mut email_builder = Message::builder();
    if mail.from.is_some() {
        email_builder = email_builder.from(mail.from.unwrap().parse().unwrap());
    }
    let email = email_builder.to(mail.to.parse().unwrap())
        .subject(mail.subject)
        .header(ContentType::TEXT_PLAIN)
        .body(mail.body.clone())
        .unwrap(); // TODO: hell no

    let res = mailer.send(&email);
    println!("{:?}", res);
    SmtpResult::Success
}

fn codesys_path(path: &Path) -> Result<PathBuf, SmtpError> {
    let base_path = Path::new("/var/opt/codesys/PlcLogic/");
    let complete_path = base_path.join(path);
    
    if !complete_path.is_file() {
        return Err( SmtpError { error: 129, smtp_code: None });
    }

    let true_path = complete_path.canonicalize().unwrap();
    if !true_path.starts_with(base_path) {
        return Err(SmtpError { error: 130, smtp_code: None });
    }
    Ok(true_path)
}
