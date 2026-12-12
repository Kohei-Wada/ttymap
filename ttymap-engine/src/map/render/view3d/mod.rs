//! Bird's-eye 3D view. Each tile's geometry is extracted once into a
//! scene; a frame projects the scenes through a perspective camera.

#[allow(dead_code)] // until `View3dRenderer` draws
mod camera;
#[allow(dead_code)] // until `View3dRenderer` draws
mod layers;
#[allow(dead_code)] // until `View3dRenderer` draws
mod look;
#[allow(dead_code)] // until `View3dRenderer` draws
mod scene;

pub struct View3dRenderer;
