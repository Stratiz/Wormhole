//! Helpers for `.rbxm` / `.rbxmx` model files.

use std::collections::HashMap;

use anyhow::Result;
use rbx_dom_weak::types::{Ref, Variant};
use rbx_dom_weak::{Ustr, WeakDom};

pub fn xml_to_binary(xml: &[u8]) -> Result<Vec<u8>> {
    let dom = rbx_xml::from_reader_default(xml)?;
    let mut out = Vec::new();
    rbx_binary::to_writer(&mut out, &dom, dom.root().children())?;
    Ok(out)
}

pub fn binary_to_xml(binary: &[u8]) -> Result<Vec<u8>> {
    let dom = rbx_binary::from_reader(binary)?;
    let mut out = Vec::new();
    rbx_xml::to_writer_default(&mut out, &dom, dom.root().children())?;
    Ok(out)
}

/// Properties that change on every save without the content changing.
const VOLATILE: &[&str] = &[
    "UniqueId",
    "HistoryId",
    "SourceAssetId",
    "Capabilities",
    "DefinesCapabilities",
];

/// Compares two binary models by content rather than bytes, so that pushing a
/// model Studio re-serialized but did not change does not rewrite the file.
/// The root instances' names are ignored: the file name decides those.
pub fn same_content(a: &[u8], b: &[u8]) -> bool {
    if a == b {
        return true;
    }
    let (Ok(a), Ok(b)) = (rbx_binary::from_reader(a), rbx_binary::from_reader(b)) else {
        return false;
    };
    let a_paths = ref_paths(&a);
    let b_paths = ref_paths(&b);
    let a_roots = a.root().children();
    let b_roots = b.root().children();
    a_roots.len() == b_roots.len()
        && a_roots
            .iter()
            .zip(b_roots)
            .all(|(x, y)| same_instance(&a, *x, &a_paths, &b, *y, &b_paths, true))
}

/// Maps every referent to a positional path so Ref properties can be compared.
fn ref_paths(dom: &WeakDom) -> HashMap<Ref, Vec<usize>> {
    let mut paths = HashMap::new();
    let mut stack: Vec<(Ref, Vec<usize>)> = vec![(dom.root_ref(), Vec::new())];
    while let Some((referent, path)) = stack.pop() {
        if let Some(instance) = dom.get_by_ref(referent) {
            for (index, child) in instance.children().iter().enumerate() {
                let mut child_path = path.clone();
                child_path.push(index);
                stack.push((*child, child_path));
            }
        }
        paths.insert(referent, path);
    }
    paths
}

fn same_instance(
    a: &WeakDom,
    a_ref: Ref,
    a_paths: &HashMap<Ref, Vec<usize>>,
    b: &WeakDom,
    b_ref: Ref,
    b_paths: &HashMap<Ref, Vec<usize>>,
    is_root: bool,
) -> bool {
    let (Some(x), Some(y)) = (a.get_by_ref(a_ref), b.get_by_ref(b_ref)) else {
        return false;
    };
    if (!is_root && x.name != y.name)
        || x.class != y.class
        || x.children().len() != y.children().len()
    {
        return false;
    }
    let relevant = |props: &rbx_dom_weak::UstrMap<Variant>| -> Vec<(Ustr, Variant)> {
        let mut list: Vec<(Ustr, Variant)> = props
            .iter()
            .filter(|(key, _)| !VOLATILE.contains(&key.as_str()))
            .map(|(key, value)| (*key, value.clone()))
            .collect();
        list.sort_by(|p, q| p.0.as_str().cmp(q.0.as_str()));
        list
    };
    let xp = relevant(&x.properties);
    let yp = relevant(&y.properties);
    if xp.len() != yp.len() {
        return false;
    }
    for ((xk, xv), (yk, yv)) in xp.iter().zip(&yp) {
        if xk != yk {
            return false;
        }
        let equal = match (xv, yv) {
            (Variant::Ref(xr), Variant::Ref(yr)) => a_paths.get(xr) == b_paths.get(yr),
            _ => xv == yv,
        };
        if !equal {
            return false;
        }
    }
    x.children()
        .iter()
        .zip(y.children())
        .all(|(xc, yc)| same_instance(a, *xc, a_paths, b, *yc, b_paths, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom_weak::InstanceBuilder;

    fn model(name: &str, value: f32) -> Vec<u8> {
        let dom = WeakDom::new(
            InstanceBuilder::new("DataModel").with_child(
                InstanceBuilder::new("Part")
                    .with_name(name)
                    .with_property("Transparency", value)
                    .with_child(InstanceBuilder::new("Folder").with_name("Inner")),
            ),
        );
        let mut out = Vec::new();
        rbx_binary::to_writer(&mut out, &dom, dom.root().children()).unwrap();
        out
    }

    #[test]
    fn compares_by_content() {
        assert!(same_content(&model("A", 0.5), &model("A", 0.5)));
        assert!(!same_content(&model("A", 0.5), &model("A", 0.25)));
        // Root names come from file names, so they don't count.
        assert!(same_content(&model("A", 0.5), &model("B", 0.5)));
    }

    #[test]
    fn xml_round_trip() {
        let binary = model("A", 0.5);
        let xml = binary_to_xml(&binary).unwrap();
        assert!(String::from_utf8_lossy(&xml).contains("<roblox"));
        assert!(same_content(&xml_to_binary(&xml).unwrap(), &binary));
    }
}
