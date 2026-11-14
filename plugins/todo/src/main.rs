#[cfg(feature = "web")]
mod protocol;

#[cfg(feature = "web")]
mod web;

fn main() {
    #[cfg(feature = "web")]
    canopy_plugin::launch(web::App);
}
