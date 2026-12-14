use anyhow::Result;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use thiserror::Error;

use crate::recipe::Recipe;

#[derive(Error, Debug)]
pub enum DecodeError {
    #[error("Failed to decode recipe deeplink")]
    AllMethodsFailed,
}

pub fn encode(recipe: &Recipe) -> Result<String, serde_json::Error> {
    let recipe_json = serde_json::to_string(recipe)?;
    let encoded = URL_SAFE_NO_PAD.encode(recipe_json.as_bytes());
    Ok(encoded)
}

pub fn decode(link: &str) -> Result<Recipe, DecodeError> {
    let decoded_bytes = URL_SAFE_NO_PAD
        .decode(link)
        .map_err(|_| DecodeError::AllMethodsFailed)?;
    let recipe_json =
        String::from_utf8(decoded_bytes).map_err(|_| DecodeError::AllMethodsFailed)?;
    serde_json::from_str(&recipe_json).map_err(|_| DecodeError::AllMethodsFailed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::Recipe;

    fn create_test_recipe() -> Recipe {
        Recipe::builder()
            .title("Test Recipe")
            .description("A test recipe for deeplink encoding/decoding")
            .instructions("Act as a helpful assistant")
            .build()
            .expect("Failed to build test recipe")
    }

    #[test]
    fn test_encode_decode_round_trip() {
        let original_recipe = create_test_recipe();

        let encoded = encode(&original_recipe).expect("Failed to encode recipe");
        assert!(!encoded.is_empty());

        let decoded_recipe = decode(&encoded).expect("Failed to decode recipe");

        assert_eq!(original_recipe.title, decoded_recipe.title);
        assert_eq!(original_recipe.description, decoded_recipe.description);
        assert_eq!(original_recipe.instructions, decoded_recipe.instructions);
        assert_eq!(original_recipe.version, decoded_recipe.version);
    }

    #[test]
    fn test_decode_invalid_input() {
        let result = decode("invalid_base64!");
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), DecodeError::AllMethodsFailed));
    }
}
