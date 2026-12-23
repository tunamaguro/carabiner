use std::collections::BTreeMap;

use crate::{Error, Migration};

pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(crate) fn checksum(query: &str) -> String {
    format!("{:016x}", fnv1a(query.as_bytes()))
}

pub(crate) fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub(crate) fn index_by_name<E>(
    migrations: &[Migration],
) -> Result<BTreeMap<&str, &Migration>, Error<E>> {
    let mut by_name = BTreeMap::new();
    for migration in migrations {
        if by_name.insert(migration.name.as_ref(), migration).is_some() {
            return Err(Error::DuplicateName {
                name: migration.name.to_string(),
            });
        }
    }
    Ok(by_name)
}

pub(crate) fn plan<'a, E>(
    mut by_name: BTreeMap<&str, &'a Migration>,
    applied: &[(String, String)],
) -> Result<Vec<&'a Migration>, Error<E>> {
    for (name, sum) in applied {
        if let Some(migration) = by_name.remove(name.as_str())
            && checksum(&migration.query) != *sum
        {
            return Err(Error::ChecksumMismatch { name: name.clone() });
        }
    }
    Ok(by_name.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::checksum;

    #[test]
    fn checksum_stays_fnv1a_because_databases_store_it() {
        assert_eq!(checksum(""), "cbf29ce484222325");
        assert_eq!(checksum("a"), "af63dc4c8601ec8c");
    }
}
