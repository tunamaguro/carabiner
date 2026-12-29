use std::collections::HashMap;
use std::collections::hash_map::Entry;

use crate::Key;

/// 追加した順序を保つ、重複のない[`Key`]と値の対応表
///
/// キーでも位置でも参照できる。等しいかどうかは順序も含めて比べる。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderedMap<'a, V> {
    entries: Vec<(Key<'a>, V)>,
}

impl<'a, V> OrderedMap<'a, V> {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// キーの数に比例する時間がかかる
    pub fn get(&self, key: &str) -> Option<&V> {
        self.iter().find(|(k, _)| k.as_str() == key).map(|(_, v)| v)
    }

    /// 0から数えて`index`番目のキーと値を返す
    pub fn get_index(&self, index: usize) -> Option<(&Key<'a>, &V)> {
        self.entries.get(index).map(|(key, value)| (key, value))
    }

    /// 同じキーがすでにあれば、位置を変えずに値を置き換え、前の値を返す
    ///
    /// キーの数に比例する時間がかかる。まとめて作るときは[`FromIterator`]を使う。
    pub fn insert(&mut self, key: Key<'a>, value: V) -> Option<V> {
        if let Some((_, existing)) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            return Some(std::mem::replace(existing, value));
        }
        self.entries.push((key, value));
        None
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Key<'a>, &V)> {
        self.entries.iter().map(|(key, value)| (key, value))
    }
}

impl<V> Default for OrderedMap<'_, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a, V> FromIterator<(Key<'a>, V)> for OrderedMap<'a, V> {
    /// 同じキーが複数あれば、[`insert`](OrderedMap::insert)と同じく、最初の位置に最後の値を残す
    ///
    /// 相手が大量のキーを送ってきても遅くならないように、要素の数に比例する時間で作る。
    fn from_iter<I: IntoIterator<Item = (Key<'a>, V)>>(iter: I) -> Self {
        let mut entries: Vec<(Key<'a>, V)> = Vec::new();
        let mut positions: HashMap<Key<'a>, usize> = HashMap::new();
        for (key, value) in iter {
            match positions.entry(key) {
                Entry::Occupied(position) => entries[*position.get()].1 = value,
                Entry::Vacant(position) => {
                    entries.push((position.key().clone(), value));
                    position.insert(entries.len() - 1);
                }
            }
        }
        // 要素が1つだけの対応表が大量にあっても、`Vec`の余分な容量でメモリを使わないようにする
        entries.shrink_to_fit();
        Self { entries }
    }
}

impl<'a, V> IntoIterator for OrderedMap<'a, V> {
    type Item = (Key<'a>, V);
    type IntoIter = std::vec::IntoIter<(Key<'a>, V)>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}
