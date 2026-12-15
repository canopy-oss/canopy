use dioxus::LaunchBuilder;

fn main() {
    dioxus::logger::initialize_default();
    LaunchBuilder::new().launch(canopy_web::App);
}
