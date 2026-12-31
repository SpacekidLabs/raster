//! Dev only (`--features demo`): RASTER as a standalone app fed a test signal.
fn main() {
    nih_plug::nih_export_standalone::<raster::Raster>();
}
