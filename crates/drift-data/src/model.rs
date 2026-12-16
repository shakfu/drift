//! Hull models: faceted ship geometry as content, after Oolite's `.dat` files.
//!
//! A model is a closed polyhedron in metres, nose along `-Z`, `+Y` up. Faces
//! wind counter-clockwise seen from outside, which is what lets a renderer
//! light each facet from its own normal. [`HullModel::validate`] checks that
//! at mod link, so a mis-wound face fails loudly instead of rendering dark.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// A ship's hull geometry, referenced from [`crate::ShipVisual::model`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HullModel {
    /// Namespaced unique id (e.g. `"core:cobra_mk3"`).
    pub id: String,
    /// Vertex positions, m.
    pub vertices: Vec<[f32; 3]>,
    /// Convex polygons as indices into `vertices`, counter-clockwise from
    /// outside.
    pub faces: Vec<Vec<u32>>,
    /// Engine nozzles, where a renderer draws the exhaust glow.
    #[serde(default)]
    pub engines: Vec<Nozzle>,
}

/// An engine nozzle on a hull's stern.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nozzle {
    /// Centre of the nozzle, m.
    pub at: [f32; 3],
    /// Half-width and half-height, m.
    pub size: [f32; 2],
}

impl HullModel {
    /// Check the model is a closed, outward-wound surface with valid indices.
    ///
    /// Closed and consistent: every directed edge `a -> b` appears once and its
    /// reverse once. Outward: the enclosed volume is positive.
    pub fn validate(&self) -> Result<(), String> {
        if self.vertices.len() < 4 {
            return Err(format!(
                "{} vertices; a closed hull needs at least 4",
                self.vertices.len()
            ));
        }
        if let Some(i) = self
            .vertices
            .iter()
            .position(|v| v.iter().any(|c| !c.is_finite()))
        {
            return Err(format!("vertex {i} is not finite"));
        }
        let n = self.vertices.len() as u32;
        let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
        for (f, face) in self.faces.iter().enumerate() {
            if face.len() < 3 {
                return Err(format!("face {f} has {} vertices", face.len()));
            }
            if let Some(&i) = face.iter().find(|&&i| i >= n) {
                return Err(format!("face {f} indexes vertex {i}, but there are {n}"));
            }
            for k in 0..face.len() {
                let edge = (face[k], face[(k + 1) % face.len()]);
                if edge.0 == edge.1 {
                    return Err(format!("face {f} repeats vertex {}", edge.0));
                }
                *edges.entry(edge).or_default() += 1;
            }
        }
        for (&(a, b), &count) in &edges {
            if count > 1 {
                return Err(format!(
                    "edge {a}->{b} is wound the same way by {count} faces"
                ));
            }
            if !edges.contains_key(&(b, a)) {
                return Err(format!(
                    "edge {a}->{b} has no opposite face: the hull is open or mis-wound"
                ));
            }
        }
        if self.volume() <= 0.0 {
            return Err("faces wind inward (clockwise from outside)".into());
        }
        if let Some(i) = self
            .engines
            .iter()
            .position(|e| !(e.size[0] > 0.0 && e.size[1] > 0.0))
        {
            return Err(format!("engine {i} has a non-positive size"));
        }
        Ok(())
    }

    /// Signed enclosed volume, m^3: positive when faces wind outward.
    pub fn volume(&self) -> f32 {
        let v = |i: u32| {
            let [x, y, z] = self.vertices[i as usize];
            (x, y, z)
        };
        let mut six = 0.0;
        for face in &self.faces {
            let a = v(face[0]);
            for k in 1..face.len() - 1 {
                let (b, c) = (v(face[k]), v(face[k + 1]));
                // a . (b x c)
                six += a.0 * (b.1 * c.2 - b.2 * c.1)
                    + a.1 * (b.2 * c.0 - b.0 * c.2)
                    + a.2 * (b.0 * c.1 - b.1 * c.0);
            }
        }
        six / 6.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit tetrahedron, wound outward.
    fn tetra() -> HullModel {
        HullModel {
            id: "t:tetra".into(),
            vertices: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            faces: vec![vec![0, 2, 1], vec![0, 1, 3], vec![0, 3, 2], vec![1, 2, 3]],
            engines: vec![Nozzle {
                at: [0.0, 0.0, 1.0],
                size: [0.1, 0.1],
            }],
        }
    }

    #[test]
    fn a_closed_outward_hull_is_valid() {
        let t = tetra();
        assert_eq!(t.validate(), Ok(()));
        assert!((t.volume() - 1.0 / 6.0).abs() < 1e-6);
    }

    #[test]
    fn an_inside_out_hull_is_rejected() {
        let mut t = tetra();
        t.faces.iter_mut().for_each(|f| f.reverse());
        assert!(t.validate().unwrap_err().contains("inward"));
    }

    #[test]
    fn one_flipped_face_is_rejected() {
        let mut t = tetra();
        t.faces[3].reverse();
        assert!(t.validate().is_err());
    }

    #[test]
    fn an_open_hull_is_rejected() {
        let mut t = tetra();
        t.faces.pop();
        assert!(t.validate().unwrap_err().contains("no opposite face"));
    }

    #[test]
    fn bad_indices_and_engines_are_rejected() {
        let mut t = tetra();
        t.faces[0][0] = 9;
        assert!(t.validate().unwrap_err().contains("indexes vertex 9"));
        let mut t = tetra();
        t.engines[0].size = [0.0, 1.0];
        assert!(t.validate().unwrap_err().contains("engine 0"));
    }

    #[test]
    fn model_ron_parses() {
        let src = r#"(id: "m:x", vertices: [(0,0,0), (1,0,0), (0,1,0), (0,0,1)],
            faces: [[0,2,1], [0,1,3], [0,3,2], [1,2,3]],
            engines: [(at: (0,0,1), size: (0.1, 0.1))])"#;
        let m: HullModel = ron::from_str(src).unwrap();
        assert_eq!(m.validate(), Ok(()));
    }
}
