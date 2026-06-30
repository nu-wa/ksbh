use std::borrow::Borrow;
use std::fmt;
use std::hash::Hash;
use std::ops::Deref;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

// ── KsbhStr ────────────────────────────────────────────────────────────────

/// Shared immutable string. Backed by `Arc<str>`.
#[derive(Clone)]
pub struct KsbhStr {
    pub inner: Arc<str>,
}

impl KsbhStr {
    pub fn new(s: &str) -> Self {
        Self {
            inner: Arc::from(s),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.inner
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

impl Deref for KsbhStr {
    type Target = str;

    fn deref(&self) -> &str {
        &self.inner
    }
}

impl AsRef<str> for KsbhStr {
    fn as_ref(&self) -> &str {
        &self.inner
    }
}

impl Borrow<str> for KsbhStr {
    fn borrow(&self) -> &str {
        &self.inner
    }
}

impl From<&str> for KsbhStr {
    fn from(s: &str) -> Self {
        Self {
            inner: Arc::from(s),
        }
    }
}

impl From<String> for KsbhStr {
    fn from(s: String) -> Self {
        Self {
            inner: Arc::from(s.as_str()),
        }
    }
}

impl From<&String> for KsbhStr {
    fn from(s: &String) -> Self {
        Self {
            inner: Arc::from(s.as_str()),
        }
    }
}

impl From<KsbhHeapStr> for KsbhStr {
    fn from(s: KsbhHeapStr) -> Self {
        Self {
            inner: Arc::from(s.inner.as_str()),
        }
    }
}

impl fmt::Display for KsbhStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.inner, f)
    }
}

impl fmt::Debug for KsbhStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl PartialEq for KsbhStr {
    fn eq(&self, other: &Self) -> bool {
        self.inner.as_ref() == other.inner.as_ref()
    }
}

impl Eq for KsbhStr {}

impl PartialOrd for KsbhStr {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for KsbhStr {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.inner.as_ref().cmp(other.inner.as_ref())
    }
}

impl Hash for KsbhStr {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.inner.as_ref().hash(state);
    }
}

impl PartialEq<str> for KsbhStr {
    fn eq(&self, other: &str) -> bool {
        self.inner.as_ref() == other
    }
}

impl PartialEq<&str> for KsbhStr {
    fn eq(&self, other: &&str) -> bool {
        self.inner.as_ref() == *other
    }
}

impl PartialEq<KsbhStr> for str {
    fn eq(&self, other: &KsbhStr) -> bool {
        self == other.inner.as_ref()
    }
}

impl PartialEq<KsbhStr> for &str {
    fn eq(&self, other: &KsbhStr) -> bool {
        *self == other.inner.as_ref()
    }
}

impl serde::Serialize for KsbhStr {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.inner.as_ref().serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for KsbhStr {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s: String = serde::Deserialize::deserialize(deserializer)?;
        Ok(KsbhStr {
            inner: Arc::from(s.as_str()),
        })
    }
}

// ── KsbhHeapStr ────────────────────────────────────────────────────────────

/// Heap-allocated owned string. Used at serde/FFI boundaries.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KsbhHeapStr {
    pub inner: String,
}

impl KsbhHeapStr {
    pub fn new(s: &str) -> Self {
        Self {
            inner: s.to_owned(),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.inner
    }

    pub fn into_ksbh_str(self) -> KsbhStr {
        KsbhStr {
            inner: Arc::from(self.inner.as_str()),
        }
    }

    pub fn into_string(self) -> String {
        self.inner
    }
}

impl Deref for KsbhHeapStr {
    type Target = str;

    fn deref(&self) -> &str {
        &self.inner
    }
}

impl AsRef<str> for KsbhHeapStr {
    fn as_ref(&self) -> &str {
        &self.inner
    }
}

impl Borrow<str> for KsbhHeapStr {
    fn borrow(&self) -> &str {
        &self.inner
    }
}

impl From<String> for KsbhHeapStr {
    fn from(s: String) -> Self {
        Self { inner: s }
    }
}

impl From<&str> for KsbhHeapStr {
    fn from(s: &str) -> Self {
        Self {
            inner: s.to_owned(),
        }
    }
}

impl From<KsbhHeapStr> for String {
    fn from(s: KsbhHeapStr) -> Self {
        s.inner
    }
}

impl fmt::Display for KsbhHeapStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.inner, f)
    }
}

impl fmt::Debug for KsbhHeapStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl serde::Serialize for KsbhHeapStr {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.inner.serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for KsbhHeapStr {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s: String = serde::Deserialize::deserialize(deserializer)?;
        Ok(KsbhHeapStr { inner: s })
    }
}

impl PartialEq<str> for KsbhHeapStr {
    fn eq(&self, other: &str) -> bool {
        self.inner == other
    }
}

impl PartialEq<&str> for KsbhHeapStr {
    fn eq(&self, other: &&str) -> bool {
        self.inner == *other
    }
}

// ── KsbhPathBuf ────────────────────────────────────────────────────────────

/// File system path. Newtype over `PathBuf`.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KsbhPathBuf {
    pub inner: PathBuf,
}

impl KsbhPathBuf {
    pub fn as_path(&self) -> &Path {
        &self.inner
    }
}

impl Deref for KsbhPathBuf {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.inner
    }
}

impl AsRef<Path> for KsbhPathBuf {
    fn as_ref(&self) -> &Path {
        &self.inner
    }
}

impl std::borrow::Borrow<Path> for KsbhPathBuf {
    fn borrow(&self) -> &Path {
        &self.inner
    }
}

impl From<PathBuf> for KsbhPathBuf {
    fn from(p: PathBuf) -> Self {
        Self { inner: p }
    }
}

impl From<&str> for KsbhPathBuf {
    fn from(s: &str) -> Self {
        Self {
            inner: PathBuf::from(s),
        }
    }
}

impl From<&Path> for KsbhPathBuf {
    fn from(p: &Path) -> Self {
        Self {
            inner: PathBuf::from(p),
        }
    }
}

impl From<KsbhPathBuf> for PathBuf {
    fn from(p: KsbhPathBuf) -> Self {
        p.inner
    }
}

impl fmt::Debug for KsbhPathBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl fmt::Display for KsbhPathBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner.display())
    }
}

impl serde::Serialize for KsbhPathBuf {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.inner.serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for KsbhPathBuf {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let p: PathBuf = serde::Deserialize::deserialize(deserializer)?;
        Ok(KsbhPathBuf { inner: p })
    }
}

// ── KsbhBoxError ───────────────────────────────────────────────────────────

/// Boxed error trait object.
pub struct KsbhBoxError {
    pub inner: Box<dyn std::error::Error + Send + Sync + 'static>,
}

impl KsbhBoxError {
    pub fn new<E: std::error::Error + Send + Sync + 'static>(err: E) -> Self {
        Self {
            inner: Box::new(err),
        }
    }
}

impl Deref for KsbhBoxError {
    type Target = dyn std::error::Error + Send + Sync + 'static;

    fn deref(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
        &*self.inner
    }
}

impl fmt::Debug for KsbhBoxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl fmt::Display for KsbhBoxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.inner, f)
    }
}

impl std::error::Error for KsbhBoxError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.inner.source()
    }
}

impl From<Box<dyn std::error::Error + Send + Sync + 'static>> for KsbhBoxError {
    fn from(e: Box<dyn std::error::Error + Send + Sync + 'static>) -> Self {
        Self { inner: e }
    }
}

// ── KsbhMap ────────────────────────────────────────────────────────────────

/// Concurrent hash map for shared, multi-threaded access.
pub struct KsbhMap<K, V>
where
    K: Eq + Hash,
{
    pub inner: dashmap::DashMap<K, V>,
}

impl<K, V> Deref for KsbhMap<K, V>
where
    K: Eq + Hash,
{
    type Target = dashmap::DashMap<K, V>;

    fn deref(&self) -> &dashmap::DashMap<K, V> {
        &self.inner
    }
}

// Loud-failure Clone: DashMap's `Clone` impl deep-copies every shard and is
// rarely what callers want. Watchers/reflectors cloned at startup will forever
// diverge from the live map that the reconcile path mutates. To share a map
// across closures, wrap it in `Arc<KsbhMap<_, _>>` and clone the `Arc`.
//
// This impl exists to make that mistake loud at runtime instead of a silent
// correctness bug. See ksbh-cert-rotation bug postmortem (2026-06).
impl<K, V> Clone for KsbhMap<K, V>
where
    K: Eq + Hash,
{
    fn clone(&self) -> Self {
        panic!(
            "KsbhMap::clone() deep-copies the inner DashMap and desyncs watchers from the reconcile path. Use Arc<KsbhMap<...>> to share."
        )
    }
}

impl<K, V> KsbhMap<K, V>
where
    K: Eq + Hash,
{
    pub fn new() -> Self {
        Self {
            inner: dashmap::DashMap::new(),
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: dashmap::DashMap::with_capacity(capacity),
        }
    }
}

impl<K, V> Default for KsbhMap<K, V>
where
    K: Eq + Hash,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> fmt::Debug for KsbhMap<K, V>
where
    K: Eq + Hash + fmt::Debug,
    V: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

// ── KsbhHashMap ────────────────────────────────────────────────────────────

/// Single-threaded or immutable hash map.
pub struct KsbhHashMap<K, V> {
    pub inner: hashbrown::HashMap<K, V>,
}

impl<K, V> Deref for KsbhHashMap<K, V> {
    type Target = hashbrown::HashMap<K, V>;

    fn deref(&self) -> &hashbrown::HashMap<K, V> {
        &self.inner
    }
}

impl<K, V> std::ops::DerefMut for KsbhHashMap<K, V> {
    fn deref_mut(&mut self) -> &mut hashbrown::HashMap<K, V> {
        &mut self.inner
    }
}

impl<K, V> KsbhHashMap<K, V> {
    pub fn new() -> Self {
        Self {
            inner: hashbrown::HashMap::new(),
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: hashbrown::HashMap::with_capacity(capacity),
        }
    }
}

impl<K, V> Default for KsbhHashMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> fmt::Debug for KsbhHashMap<K, V>
where
    K: fmt::Debug,
    V: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl<K, V> Clone for KsbhHashMap<K, V>
where
    K: Clone,
    V: Clone,
{
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<K, V> PartialEq for KsbhHashMap<K, V>
where
    K: Eq + Hash,
    V: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<K, V> Eq for KsbhHashMap<K, V>
where
    K: Eq + Hash,
    V: Eq,
{
}

impl<K, V> serde::Serialize for KsbhHashMap<K, V>
where
    K: serde::Serialize + Eq + Hash,
    V: serde::Serialize,
{
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.inner.serialize(serializer)
    }
}

impl<'de, K, V> serde::Deserialize<'de> for KsbhHashMap<K, V>
where
    K: serde::Deserialize<'de> + Eq + Hash,
    V: serde::Deserialize<'de>,
{
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let m = hashbrown::HashMap::deserialize(deserializer)?;
        Ok(Self { inner: m })
    }
}

// ── KsbhVec ────────────────────────────────────────────────────────────────

/// Vector alias with controlled API surface.
pub struct KsbhVec<T> {
    pub inner: Vec<T>,
}

impl<T> Deref for KsbhVec<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Vec<T> {
        &self.inner
    }
}

impl<T> std::ops::DerefMut for KsbhVec<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        &mut self.inner
    }
}

impl<T> KsbhVec<T> {
    pub fn new() -> Self {
        Self { inner: Vec::new() }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Vec::with_capacity(capacity),
        }
    }

    pub fn into_inner(self) -> Vec<T> {
        self.inner
    }
}

impl<T> Default for KsbhVec<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> From<Vec<T>> for KsbhVec<T> {
    fn from(v: Vec<T>) -> Self {
        Self { inner: v }
    }
}

impl<T> From<KsbhVec<T>> for Vec<T> {
    fn from(v: KsbhVec<T>) -> Self {
        v.inner
    }
}

impl<T> FromIterator<T> for KsbhVec<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self {
            inner: Vec::from_iter(iter),
        }
    }
}

impl<T> IntoIterator for KsbhVec<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        self.inner.into_iter()
    }
}

impl<'a, T> IntoIterator for &'a KsbhVec<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.inner.iter()
    }
}

impl<'a, T> IntoIterator for &'a mut KsbhVec<T> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.inner.iter_mut()
    }
}

impl<T> Extend<T> for KsbhVec<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        self.inner.extend(iter);
    }
}

impl<T> AsRef<[T]> for KsbhVec<T> {
    fn as_ref(&self) -> &[T] {
        &self.inner
    }
}

impl<T> fmt::Debug for KsbhVec<T>
where
    T: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl<T> Clone for KsbhVec<T>
where
    T: Clone,
{
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T> PartialEq for KsbhVec<T>
where
    T: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<T> Eq for KsbhVec<T> where T: Eq {}

impl<T> serde::Serialize for KsbhVec<T>
where
    T: serde::Serialize,
{
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.inner.serialize(serializer)
    }
}

impl<'de, T> serde::Deserialize<'de> for KsbhVec<T>
where
    T: serde::Deserialize<'de>,
{
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Vec::deserialize(deserializer)?;
        Ok(Self { inner: v })
    }
}

// ── KsbhArc ────────────────────────────────────────────────────────────────

/// Reference-counted pointer alias. Supports `?Sized` so it works
/// with `KsbhArc<str>`, `KsbhArc<[T]>`, and `KsbhArc<dyn Trait>`.
pub struct KsbhArc<T: ?Sized> {
    pub inner: std::sync::Arc<T>,
}

impl<T: ?Sized> Deref for KsbhArc<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.inner
    }
}

impl<T: ?Sized> KsbhArc<T> {
    pub fn new(val: T) -> Self
    where
        T: Sized,
    {
        Self {
            inner: std::sync::Arc::new(val),
        }
    }

    pub fn into_inner(self) -> std::sync::Arc<T> {
        self.inner
    }
}

impl<T: ?Sized> Clone for KsbhArc<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T: ?Sized> From<std::sync::Arc<T>> for KsbhArc<T> {
    fn from(a: std::sync::Arc<T>) -> Self {
        Self { inner: a }
    }
}

impl<T: ?Sized> From<KsbhArc<T>> for std::sync::Arc<T> {
    fn from(a: KsbhArc<T>) -> Self {
        a.inner
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for KsbhArc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl<T: ?Sized + PartialEq> PartialEq for KsbhArc<T> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<T: ?Sized + Eq> Eq for KsbhArc<T> {}

impl<T: ?Sized + Hash> Hash for KsbhArc<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.inner.hash(state);
    }
}

impl<T: ?Sized + PartialOrd> PartialOrd for KsbhArc<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.inner.partial_cmp(&other.inner)
    }
}

impl<T: ?Sized + Ord> Ord for KsbhArc<T> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.inner.cmp(&other.inner)
    }
}

impl<T: ?Sized + fmt::Display> fmt::Display for KsbhArc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.inner, f)
    }
}

unsafe impl<T: ?Sized + Send + Sync> Send for KsbhArc<T> {}
unsafe impl<T: ?Sized + Send + Sync> Sync for KsbhArc<T> {}

impl<T: Default> Default for KsbhArc<T> {
    fn default() -> Self {
        Self {
            inner: std::sync::Arc::new(T::default()),
        }
    }
}
