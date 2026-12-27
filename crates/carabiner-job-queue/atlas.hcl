locals {
  indented_sql = "{{ sql . \"    \" }}"
}

env "postgres" {
  src = "file://schema/postgres.sql"
  dev = getenv("ATLAS_POSTGRES_DEV_URL")
  migration {
    dir = "file://migrations/postgres"
  }
  format {
    migrate {
      diff = local.indented_sql
    }
  }
}

env "rusqlite" {
  src = "file://schema/rusqlite.sql"
  dev = "sqlite://dev?mode=memory"
  migration {
    dir = "file://migrations/rusqlite"
  }
  format {
    migrate {
      diff = local.indented_sql
    }
  }
}
