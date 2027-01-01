//! Dil modelinin serbest metninden şemaya uygun JSON çıkarır.
//!
//! Model çıktısı üretildikten SONRA denetlenir; üretim sırasında token
//! seçimini kısıtlayan bir yöntem (grammar-constrained decoding) değildir.
//!
//! ```
//! use schema_gate::{Gate, provider::Scripted};
//! use serde_json::json;
//!
//! let schema = json!({"type": "object", "required": ["yas"],
//!                     "properties": {"yas": {"type": "integer"}}});
//! let gate = Gate::new(schema).unwrap();
//! let mut model = Scripted::new(["Tabii!\n```json\n{\"yas\": \"kırk\"}\n```", "{\"yas\": 40}"]);
//! let ok = gate.run(&mut model, "Ali kırk yaşında.").unwrap();
//! assert_eq!(ok.value, json!({"yas": 40}));
//! assert_eq!(ok.record.attempts.len(), 2);
//! ```

pub mod extract;
pub mod gate;
pub mod provider;

pub use gate::{Accepted, Attempt, Cause, Class, Failed, Gate, Record, Violation};
pub use provider::{Completion, Message, Provider, ProviderError};
