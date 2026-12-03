use laravel::testing::prelude::*;

#[laravel::test]
async fn the_health_check_reports_the_database(app: Application) {
    app.get("/api/healthz")
        .await
        .assert_ok()
        .assert_json(json!({ "status": "ok", "db": "ok" }));
}
