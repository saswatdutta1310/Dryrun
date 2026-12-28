fn main() {
    let _ = dryrun_core::crate_name();
}

#[cfg(test)]
mod tests {
    #[test]
    fn core_is_linked() {
        assert_eq!(dryrun_core::crate_name(), "dryrun-core");
    }
}
