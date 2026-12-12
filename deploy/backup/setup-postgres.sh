#!/bin/sh
# Generate independent passwords once on the operator's host.
set -euC
umask 077
cd "$(dirname "$0")"
if [ -e backup.env ] || [ -e postgres.env ]; then
    echo "Existing settings found. Keep both files with the original database." >&2
    exit 1
fi
admin=$(openssl rand -hex 32)
app=$(openssl rand -hex 32)
printf 'POSTGRES_PASSWORD=%s\nHOPTERM_DB_PASSWORD=%s\n' "$admin" "$app" > postgres.env
printf 'HOPTERM_BACKUP_DATABASE_URL=postgresql://hopterm:%s@postgres:5432/hopterm\nHOPTERM_BACKUP_ALLOW_PLAINTEXT=1\n' "$app" > backup.env
echo "Created private credentials. Start with docker compose -f compose.postgres.yaml up -d --build"
