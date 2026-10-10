fn main() {
    #[cfg(feature = "server")]
    dioxus::serve(canopy::router);

    #[cfg(not(feature = "server"))]
    canopy_web::launch(canopy::App);
}
