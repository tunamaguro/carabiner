env "postgres" {
  src = "file://schema/postgres.sql"
  dev = getenv("ATLAS_POSTGRES_DEV_URL")
  migration {
    dir = "file://migrations/postgres"
  }
}

env "sqlite" {
  src = "file://schema/sqlite.sql"
  dev = "sqlite://dev?mode=memory"
  migration {
    dir = "file://migrations/sqlite"
  }
}
