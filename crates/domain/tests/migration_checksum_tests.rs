//! Guards against ever repeating the mistake this test was added to
//! catch: editing an already-applied migration file. sqlx records a
//! SHA-384 checksum of each migration's full contents (comments
//! included) in `_sqlx_migrations` the first time it runs; changing the
//! file afterwards makes every database that already ran it refuse to
//! open with "migration N was previously applied but has been modified",
//! which `main`'s startup path treats as fatal.
//!
//! This pins the checksum of every migration that has ever shipped (i.e.
//! every one at or before the version this test last asserted). Adding a
//! new migration is fine and expected — add its own entry here once it
//! ships. Editing the SQL of any migration already listed here, for any
//! reason, including a comment-only change, is not: fix the mistake by
//! reverting the file and writing a new migration instead, the same way
//! commit f054054 did.
#[test]
fn already_shipped_migrations_have_not_been_modified() {
    let migrator = sqlx::migrate!("./migrations");

    let expected: &[(i64, &str)] = &[
        (
            1,
            "fd614758a6ecfe577dc80908ff8ca1e4d20d361a35e339b10bec72afc431e92306133768d783a6c4a133fffff886a4ac",
        ),
        (
            2,
            "b5a4b9df73ff1ef4a18c45521d861c5d2c50a684daa8dfc57a76a3a9f7d65e067c5962e9cad770b57f946348419422ce",
        ),
        (
            3,
            "ae65b28f31c6bb9b09e23b595d3070a96ebc48e70e040fbd9254bb1ce3e000620612ede698f887a68974cc480533a186",
        ),
    ];

    for &(version, expected_checksum) in expected {
        let migration = migrator
            .iter()
            .find(|m| m.version == version)
            .unwrap_or_else(|| panic!("expected migration {version} to still exist"));
        let actual_checksum = migration
            .checksum
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        assert_eq!(
            actual_checksum, expected_checksum,
            "migration {version} ({}) has been edited after shipping — revert it and add a new \
             migration instead, don't update this test's expected checksum",
            migration.description
        );
    }
}
