//! Nookrel domain rules, deterministic decimal calculations, workbook calculation core, and integrity helpers.
//!
//! Boundary: this crate MUST NOT depend on any Web framework, HTTP client,
//! database driver, or async runtime.

pub mod table_formula_core;
pub mod workbook_calc;

#[cfg(not(target_arch = "wasm32"))]
mod native_domain {
    use base64::Engine as _;
    use nookrel_contracts::ContractError;
    use rust_decimal::Decimal;
    use sha2::{Digest as _, Sha256};
    use subtle::ConstantTimeEq as _;

    /// Sum monetary amounts in the same currency without floating-point drift.
    pub fn sum_money(values: &[Decimal]) -> Decimal {
        values.iter().copied().fold(Decimal::ZERO, |acc, v| acc + v)
    }

    /// Content-addressable BLAKE3 digest encoded as lowercase hex.
    pub fn blake3_hex(bytes: &[u8]) -> String {
        blake3::hash(bytes).to_hex().to_string()
    }

    /// Portable SHA-256 digest encoded as base64url (no padding).
    pub fn sha256_b64url(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
    }

    /// Constant-time equality check for token digests.
    pub fn digests_equal(a: &[u8], b: &[u8]) -> bool {
        a.len() == b.len() && bool::from(a.ct_eq(b))
    }

    /// Validate a non-empty resource name according to domain rules.
    pub fn validate_non_empty_name(raw: &str) -> Result<String, ContractError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ContractError::Validation {
                message_id: "common.validation.required".to_owned(),
            });
        }
        Ok(trimmed.to_owned())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn decimal_sum_is_exact() {
            let a = Decimal::new(1000, 2);
            let b = Decimal::new(2000, 2);
            assert_eq!(sum_money(&[a, b]), Decimal::new(3000, 2));
        }

        #[test]
        fn constant_time_compare_works() {
            assert!(digests_equal(b"abc", b"abc"));
            assert!(!digests_equal(b"abc", b"abd"));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native_domain::*;
