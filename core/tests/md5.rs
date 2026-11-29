use sharutils_core::md5::Md5;

fn hex(digest: [u8; 16]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn matches_known_digests_across_padding_boundaries() {
    let vectors = [
        (0, "d41d8cd98f00b204e9800998ecf8427e"),
        (55, "ef1772b6dff9a122358552954ad0df65"),
        (56, "3b0c8ac703f828b04c6c197006d17218"),
        (63, "b06521f39153d618550606be297466d5"),
        (64, "014842d480b571495a4a0363793f7367"),
        (65, "c743a45e0d2e6a95cb859adae0248435"),
        (1_000_000, "7707d6ae4e027c70eea2a935c2296f21"),
    ];
    for (length, expected) in vectors {
        let data = vec![b'a'; length];
        for chunk_size in [1, 7, 64, 8192] {
            let mut md5 = Md5::new();
            for chunk in data.chunks(chunk_size) {
                md5.update(chunk);
            }
            assert_eq!(
                hex(md5.finalize()),
                expected,
                "length {length}, chunk {chunk_size}"
            );
        }
    }
}

#[test]
fn matches_digest_for_abc() {
    let mut md5 = Md5::new();
    md5.update(b"abc");
    assert_eq!(hex(md5.finalize()), "900150983cd24fb0d6963f7d28e17f72");
}
