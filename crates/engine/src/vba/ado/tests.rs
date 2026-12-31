use super::*;
fn provider(writable: bool) -> sqlite::Database {
    sqlite::Database::open(&Capability::new(":memory:", writable, true).unwrap(), "Provider=GridCraft.SQLite").unwrap()
}
fn exec(db: &mut sqlite::Database, sql: &str) -> Data {
    db.execute(sql, &[], 4 << 20, false).unwrap()
}
#[test]
fn parameters_are_bound_and_nested_transactions_are_real() {
    let mut db = provider(true);
    exec(&mut db, "CREATE TABLE products(id INTEGER PRIMARY KEY, name TEXT)");
    let attack = "x'); DROP TABLE products; --";
    db.execute("INSERT INTO products VALUES(@id,@name)", &[("name".into(), json!(attack)), ("id".into(), json!(1))], 4 << 20, false).unwrap();
    assert_eq!(db.begin().unwrap(), 1);
    exec(&mut db, "INSERT INTO products VALUES(2,'outer')");
    assert_eq!(db.begin().unwrap(), 2);
    exec(&mut db, "INSERT INTO products VALUES(3,'inner')");
    db.rollback().unwrap();
    db.commit().unwrap();
    assert_eq!(
        exec(&mut db, "SELECT * FROM products ORDER BY id").rows,
        json!([[1, attack], [2, "outer"]]).as_array().unwrap().iter().map(|r| r.as_array().unwrap().clone()).collect::<Vec<_>>()
    );
    db.begin().unwrap();
    exec(&mut db, "DELETE FROM products");
    db.abort();
    assert_eq!(exec(&mut db, "SELECT count(*) FROM products").rows[0][0], 2);
    assert!(db.commit().is_err());
}
#[test]
fn readonly_and_unapproved_providers_cannot_write_or_change_databases() {
    assert!(Capability::new("", true, true).is_err());
    let cap = Capability::new(":memory:", false, true).unwrap();
    for text in [
        "Provider=Microsoft.ACE.OLEDB.12.0",
        "Data Source=/tmp/not-authorized.db",
        "DSN=other",
        "User ID=admin",
        "Driver={SQLite3 ODBC Driver}garbage",
    ] {
        assert!(cap.accepts(text).is_err(), "{text}");
    }
    cap.accepts("Driver={SQLite3 ODBC Driver};Database=:memory:;").unwrap();
    let mut db = provider(false);
    assert!(db.execute("CREATE TABLE nope(x)", &[], 4096, false).is_err());
    assert_eq!(exec(&mut db, "SELECT 21*2").rows[0][0], 42);
}
#[test]
fn sql_cannot_escape_the_capability_or_control_private_transactions() {
    let mut db = provider(true);
    for sql in [
        "ATTACH ':memory:' AS other",
        "VACUUM INTO '/tmp/gridcraft-must-not-create.db'",
        "PRAGMA writable_schema=ON",
        "PRAGMA journal_mode=WAL",
        "SELECT load_extension('anything')",
        "BEGIN",
        "COMMIT",
        "SAVEPOINT x",
        "SELECT 1; SELECT 2",
        "CREATE TRIGGER nope AFTER INSERT ON x BEGIN SELECT 1; END",
    ] {
        assert!(db.execute(sql, &[], 4096, false).is_err(), "{sql}");
    }
    assert_eq!(exec(&mut db, "SELECT ';--', 2 /* ; */; -- trailing").rows[0][1], 2);
}
#[test]
fn result_limits_and_interruption_roll_back_the_statement_and_leave_connection_usable() {
    let mut db = provider(true);
    exec(&mut db, "CREATE TABLE t(x)");
    assert!(db.execute("INSERT INTO t VALUES(1) RETURNING 'too large'", &[], 1, false).is_err());
    assert_eq!(exec(&mut db, "SELECT count(*) FROM t").rows[0][0], 0);
    assert!(db.execute("INSERT INTO t VALUES(2)", &[], 4096, true).is_err());
    assert_eq!(exec(&mut db, "SELECT count(*) FROM t").rows[0][0], 0);
    assert!(db.execute("WITH RECURSIVE t(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM t) SELECT sum(n) FROM t", &[], 4096, false).is_err());
    assert_eq!(exec(&mut db, "SELECT 42").rows[0][0], 42);
    for sql in ["SELECT zeroblob(1)", "SELECT 9223372036854775807", "SELECT printf('%070000d',1)"] {
        assert!(db.execute(sql, &[], 4 << 20, false).is_err());
    }
}
fn create(s: &mut State, kind: &str) -> Json {
    value(s.call(1, &json!({"op":"create","kind":kind})))
}
fn value(v: Json) -> Json {
    assert!(v.get("error").is_none(), "{v}");
    v["value"].clone()
}
fn member(s: &mut State, o: &Json, name: &str, args: Json) -> Json {
    value(s.call(1, &json!({"object":o,"member":name,"args":args})))
}
fn set(s: &mut State, o: &Json, name: &str, v: Json) {
    value(s.call(1, &json!({"op":"set","object":o,"member":name,"value":v})));
}
fn connected() -> (State, Json) {
    let mut s = State::default();
    s.configure(1, Some(Capability::new(":memory:", true, true).unwrap()));
    let c = create(&mut s, "connection");
    member(&mut s, &c, "open", json!([]));
    (s, c)
}
#[test]
fn ado_recordsets_use_field_first_arrays_and_expire_on_connection_close() {
    let (mut s, c) = connected();
    let r = create(&mut s, "recordset");
    member(&mut s, &r, "open", json!(["SELECT 1 AS id,'one' AS name UNION ALL SELECT 2,'two'", c, 3, 1, 1]));
    assert_eq!(member(&mut s, &r, "recordcount", json!([])), 2);
    let fields = member(&mut s, &r, "fields", json!([]));
    assert_eq!(member(&mut s, &fields, "count", json!([])), 2);
    let name = member(&mut s, &fields, "item", json!(["NAME"]));
    assert_eq!(member(&mut s, &name, "value", json!([])), "one");
    member(&mut s, &r, "movelast", json!([]));
    assert_eq!(member(&mut s, &name, "value", json!([])), "two");
    member(&mut s, &r, "movefirst", json!([]));
    let rows = member(&mut s, &r, "getrows", json!([]));
    assert_eq!(rows, json!({"array":{"bounds":[[0,1],[0,1]],"values":[1,2,"one","two"]}}));
    assert_eq!(member(&mut s, &r, "eof", json!([])), true);
    assert_eq!(s.call(1, &json!({"object":name,"member":"value"}))["error"]["number"], 3021);
    member(&mut s, &c, "close", json!([]));
    assert_eq!(member(&mut s, &r, "state", json!([])), 0);
}
#[test]
fn ado_commands_append_parameters_get_by_name_and_return_affected_count() {
    let (mut s, c) = connected();
    member(&mut s, &c, "execute", json!(["CREATE TABLE t(id INTEGER, text TEXT)"]));
    let cmd = create(&mut s, "command");
    set(&mut s, &cmd, "activeconnection", c.clone());
    set(&mut s, &cmd, "commandtext", json!("INSERT INTO t VALUES(@id,@text)"));
    let p1 = member(&mut s, &cmd, "createparameter", json!(["id", 3, 1, 0, 7]));
    let p2 = member(&mut s, &cmd, "createparameter", json!(["text", 202, 1, 50, "quoted ' text"]));
    let ps = member(&mut s, &cmd, "parameters", json!([]));
    assert_eq!(member(&mut s, &ps, "count", json!([])), 0);
    member(&mut s, &ps, "append", json!([p2]));
    member(&mut s, &ps, "append", json!([p1]));
    let reply = s.call(1, &json!({"object":cmd,"member":"execute","args":[{"missing":true},{"missing":true},128]}));
    assert_eq!(reply["out"][0], json!({"index":0,"value":1}));
    value(reply);
    let r = member(&mut s, &c, "execute", json!(["SELECT * FROM t"]));
    let field = member(&mut s, &r, "item", json!([0]));
    assert_eq!(member(&mut s, &field, "value", json!([])), 7);
    let bad = s.call(1, &json!({"object":cmd,"member":"createparameter","args":["x",3,1,0,"bad"]}));
    assert_eq!(bad["error"]["number"], 13);
    assert_eq!(member(&mut s, &ps, "item", json!(["ID"])), p1);
}
#[test]
fn gc_keeps_transitive_owners_and_reset_revoke_cross_document_are_isolated() {
    let (mut s, c) = connected();
    let cmd = create(&mut s, "command");
    set(&mut s, &cmd, "activeconnection", c.clone());
    let id = cmd["ref"]["id"].as_u64().unwrap();
    s.collect(1, &json!(["ado", id, "command", null]));
    assert_eq!(s.status(1)["objects"], 2);
    assert_eq!(s.call(2, &json!({"object":c,"member":"state"}))["error"]["number"], 91);
    s.reset(1);
    assert_eq!(s.status(1)["configured"], true);
    assert_eq!(s.status(1)["objects"], 0);
    assert_eq!(s.call(1, &json!({"object":c,"member":"state"}))["error"]["number"], 91);
    s.configure(1, None);
    let c = create(&mut s, "connection");
    assert_eq!(s.call(1, &json!({"object":c,"member":"open"}))["error"]["number"], 70);
}
#[test]
fn object_limit_prevents_committing_an_unreturnable_result() {
    let (mut s, c) = connected();
    member(&mut s, &c, "execute", json!(["CREATE TABLE t(x)"]));
    for _ in 1..128 {
        create(&mut s, "command");
    }
    assert_eq!(s.status(1)["objects"], 128);
    let reply = s.call(1, &json!({"object":c,"member":"execute","args":["INSERT INTO t VALUES(1) RETURNING x"]}));
    assert_eq!(reply["error"]["number"], 7);
    // Drop unreferenced objects, preserving the connection.
    s.collect(1, &json!(["ado", c["ref"]["id"], "connection", null]));
    let r = member(&mut s, &c, "execute", json!(["SELECT count(*) FROM t"]));
    let f = member(&mut s, &r, "item", json!([0]));
    assert_eq!(member(&mut s, &f, "value", json!([])), 0);
}

#[test]
fn sqlite_rollback_conflict_invalidates_outer_transaction_depth() {
    let mut db = provider(true);
    exec(&mut db, "CREATE TABLE t(x UNIQUE)");
    exec(&mut db, "INSERT INTO t VALUES(1)");
    db.begin().unwrap();
    exec(&mut db, "INSERT INTO t VALUES(2)");
    assert!(db.execute("INSERT OR ROLLBACK INTO t VALUES(1)", &[], 4096, false).is_err());
    assert_eq!(db.depth, 0);
    assert!(db.commit().is_err());
    assert_eq!(db.begin().unwrap(), 1);
    db.rollback().unwrap();
    assert_eq!(exec(&mut db, "SELECT count(*) FROM t").rows[0][0], 1);
}
#[test]
fn four_connection_limit_is_enforced_without_losing_existing_handles() {
    let (mut s, c) = connected();
    let mut more = Vec::new();
    for _ in 0..3 {
        let c = create(&mut s, "connection");
        member(&mut s, &c, "open", json!([]));
        more.push(c);
    }
    let last = create(&mut s, "connection");
    assert_eq!(s.call(1, &json!({"object":last,"member":"open"}))["error"]["number"], 7);
    member(&mut s, &c, "close", json!([]));
    member(&mut s, &last, "open", json!([]));
    assert_eq!(member(&mut s, &more[0], "state", json!([])), 1);
}

#[test]
fn confined_automation_does_not_reopen_database_paths_or_create_sidecars() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("database.sqlite");
    let cap = Capability::new(path.to_str().unwrap(), true, true).unwrap();
    let roots = crate::file_access::AutomationRoots::new(Some(directory.path()), Some(directory.path())).unwrap();
    crate::file_access::confine(roots.as_ref(), || {
        assert_eq!(Capability::new(path.to_str().unwrap(), true, true).unwrap_err().number, 70);
        assert!(sqlite::Database::open(&cap, "Provider=GridCraft.SQLite").is_err());
        let mut memory = provider(true);
        exec(&mut memory, "CREATE TABLE sample(value INTEGER)");
        assert!(!path.exists());
    });
}
