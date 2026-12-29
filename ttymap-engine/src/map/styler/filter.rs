use crate::map::tile::{PropertyValue, Props};

#[derive(Debug, Clone)]
pub enum Filter {
    Always,
    Eq(String, PropertyValue),
    NotEq(String, PropertyValue),
    In(String, Vec<PropertyValue>),
    NotIn(String, Vec<PropertyValue>),
    Lte(String, f64),
    All(Vec<Filter>),
}

impl Filter {
    pub fn eval(&self, props: &Props) -> bool {
        match self {
            Filter::Always => true,
            Filter::Eq(key, val) => props.get(key.as_str()) == Some(val),
            Filter::NotEq(key, val) => props.get(key.as_str()) != Some(val),
            Filter::In(key, vals) => props.get(key.as_str()).is_some_and(|v| vals.contains(v)),
            Filter::NotIn(key, vals) => props.get(key.as_str()).is_none_or(|v| !vals.contains(v)),
            Filter::Lte(key, val) => props
                .get(key.as_str())
                .and_then(|v| v.as_f64())
                .is_some_and(|n| n <= *val),
            Filter::All(filters) => filters.iter().all(|f| f.eval(props)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn props(pairs: &[(&str, PropertyValue)]) -> Props {
        pairs
            .iter()
            .map(|(k, v)| (Arc::from(*k), v.clone()))
            .collect()
    }

    fn s(v: &str) -> PropertyValue {
        PropertyValue::String(Arc::from(v))
    }
    fn n(v: f64) -> PropertyValue {
        PropertyValue::Number(v)
    }

    #[test]
    fn test_always() {
        assert!(Filter::Always.eval(&Props::new()));
    }

    #[test]
    fn test_eq() {
        let p = props(&[("class", s("motorway"))]);
        assert!(Filter::Eq("class".into(), s("motorway")).eval(&p));
        assert!(!Filter::Eq("class".into(), s("street")).eval(&p));
    }

    #[test]
    fn test_in() {
        let p = props(&[("class", s("stream"))]);
        let f = Filter::In("class".into(), vec![s("stream"), s("canal")]);
        assert!(f.eval(&p));
    }

    #[test]
    fn test_lte() {
        let p = props(&[("admin_level", n(4.0))]);
        assert!(Filter::Lte("admin_level".into(), 4.0).eval(&p));
        assert!(!Filter::Lte("admin_level".into(), 3.0).eval(&p));
    }

    #[test]
    fn test_all() {
        let p = props(&[("class", s("motorway")), ("structure", s("bridge"))]);
        let f = Filter::All(vec![
            Filter::Eq("class".into(), s("motorway")),
            Filter::Eq("structure".into(), s("bridge")),
        ]);
        assert!(f.eval(&p));
    }
}
