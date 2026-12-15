//! Arquivo .asar do Electron, sem depender do Node:
//! `[u32 4][u32 tamanho do cabeçalho]` + cabeçalho (pickle com o JSON do índice)
//! + os arquivos concatenados.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

const BLOCK_SIZE: usize = 4 * 1024 * 1024;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Mesmo formato do @electron/asar (o Electron só confere se a fuse de integridade estiver ligada)
fn integrity(data: &[u8]) -> Value {
    let blocks: Vec<String> = data
        .chunks(BLOCK_SIZE)
        .map(|b| hex(&Sha256::digest(b)))
        .collect();
    json!({
        "algorithm": "SHA256",
        "hash": hex(&Sha256::digest(data)),
        "blockSize": BLOCK_SIZE,
        "blocks": if blocks.is_empty() { vec![hex(&Sha256::digest([]))] } else { blocks },
    })
}

/// Empacota (caminho com `/`, conteúdo) num .asar
pub fn pack(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut root = Map::new();
    let mut body = Vec::new();
    for (path, data) in files {
        let mut dir = &mut root;
        let parts: Vec<&str> = path.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            let entry = dir
                .entry(part.to_string())
                .or_insert_with(|| json!({ "files": {} }));
            dir = entry["files"].as_object_mut().expect("pasta");
        }
        dir.insert(
            parts[parts.len() - 1].to_string(),
            json!({
                "size": data.len(),
                "offset": body.len().to_string(),
                "integrity": integrity(data),
            }),
        );
        body.extend_from_slice(data);
    }
    let header = serde_json::to_string(&json!({ "files": root })).unwrap();

    // Pickle com uma string: [u32 tamanho do payload][u32 tamanho da string][string + alinhamento]
    let padded = header.len().div_ceil(4) * 4;
    let payload = 4 + padded;
    let mut pickle = Vec::with_capacity(4 + payload);
    pickle.extend_from_slice(&(payload as u32).to_le_bytes());
    pickle.extend_from_slice(&(header.len() as u32).to_le_bytes());
    pickle.extend_from_slice(header.as_bytes());
    pickle.resize(4 + payload, 0);

    let mut out = Vec::with_capacity(8 + pickle.len() + body.len());
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&(pickle.len() as u32).to_le_bytes());
    out.extend_from_slice(&pickle);
    out.extend_from_slice(&body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lê de volta como o Electron faz (readArchiveHeaderSync + offsets)
    fn read(asar: &[u8], path: &str) -> Vec<u8> {
        let u32_at = |i: usize| u32::from_le_bytes(asar[i..i + 4].try_into().unwrap()) as usize;
        assert_eq!(u32_at(0), 4);
        let header_size = u32_at(4);
        let len = u32_at(12);
        let header: Value = serde_json::from_slice(&asar[16..16 + len]).unwrap();
        let mut node = &header;
        for part in path.split('/') {
            node = &node["files"][part];
        }
        let offset: usize = node["offset"].as_str().unwrap().parse().unwrap();
        let size = node["size"].as_u64().unwrap() as usize;
        let start = 8 + header_size + offset;
        asar[start..start + size].to_vec()
    }

    #[test]
    fn empacota_e_le_de_volta() {
        let files = vec![
            (
                "package.json".to_string(),
                br#"{"name":"concord"}"#.to_vec(),
            ),
            (
                "dist/index.html".to_string(),
                b"<html>ol\xc3\xa1</html>".to_vec(),
            ),
            ("main.js".to_string(), b"x".to_vec()),
        ];
        let asar = pack(&files);
        for (path, data) in &files {
            assert_eq!(&read(&asar, path), data, "{path}");
        }
        // Cabeçalho alinhado a 4 bytes
        let header_size = u32::from_le_bytes(asar[4..8].try_into().unwrap()) as usize;
        assert_eq!(header_size % 4, 0);
    }
}
