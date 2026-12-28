use crate::Key;

/// 追加した順序を保つ、重複のない[`Key`]と値の対応表
///
/// キーでも位置でも参照できる。等しいかどうかは順序も含めて比べる。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderedMap<V> {
    entries: Vec<(Key, V)>,
}

impl<V> OrderedMap<V> {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// `entries`のキーは重複していてはならない
    pub(crate) fn from_unique_entries(entries: Vec<(Key, V)>) -> Self {
        Self { entries }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.iter().find(|(k, _)| k.as_str() == key).map(|(_, v)| v)
    }

    /// `index`番目（0始まり）のキーと値を返す
    pub fn get_index(&self, index: usize) -> Option<(&Key, &V)> {
        self.entries.get(index).map(|(key, value)| (key, value))
    }

    /// 同じキーがすでにあれば、位置を変えずに値を置き換え、前の値を返す
    pub fn insert(&mut self, key: Key, value: V) -> Option<V> {
        if let Some((_, existing)) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            return Some(std::mem::replace(existing, value));
        }
        self.entries.push((key, value));
        None
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Key, &V)> {
        self.entries.iter().map(|(key, value)| (key, value))
    }
}

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> FromIterator<(Key, V)> for OrderedMap<V> {
    /// 同じキーが複数あれば、[`insert`](OrderedMap::insert)と同じく最後の値を残す
    fn from_iter<I: IntoIterator<Item = (Key, V)>>(iter: I) -> Self {
        let mut map = Self::new();
        for (key, value) in iter {
            map.insert(key, value);
        }
        map
    }
}

impl<V> IntoIterator for OrderedMap<V> {
    type Item = (Key, V);
    type IntoIter = std::vec::IntoIter<(Key, V)>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}
