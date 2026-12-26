use super::ForgeError;

pub const OTHER: i32 = 1;
pub const NO_ACCESS: i32 = 4;
pub const NETWORK: i32 = 5;

pub struct Failure {
    pub code: i32,
    pub message: String,
}

impl Failure {
    pub fn new(code: i32, message: impl Into<String>) -> Failure {
        Failure {
            code,
            message: message.into(),
        }
    }

    pub fn other(message: impl Into<String>) -> Failure {
        Failure::new(OTHER, message)
    }
}

impl From<ForgeError> for Failure {
    fn from(error: ForgeError) -> Failure {
        match error {
            ForgeError::Permanent(message) => Failure::new(NO_ACCESS, message),
            ForgeError::Network(message) | ForgeError::RateLimited { text: message, .. } => {
                Failure::new(NETWORK, message)
            }
            ForgeError::Other(message) => Failure::other(message),
        }
    }
}

pub fn finish(result: Result<String, Failure>) -> i32 {
    match result {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(failure) => {
            eprintln!("kamaji: {}", failure.message);
            failure.code
        }
    }
}
