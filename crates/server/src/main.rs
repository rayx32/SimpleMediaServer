fn main() -> anyhow::Result<()> {
    simple_media_server::cli(&std::env::args().skip(1).collect::<Vec<_>>())
}
