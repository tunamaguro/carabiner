set -e
export LANG=C.UTF-8
until [ -f /ca/root.crt ]; do sleep 1; done
cp /ca/root.crt /usr/local/share/ca-certificates/interop.crt
update-ca-certificates
if [ ! -f /etc/akkoma/config.exs ]; then
	/opt/akkoma/bin/pleroma_ctl instance gen --output /etc/akkoma/config.exs --output-psql /tmp/setup.psql \
		--domain akkoma.example.com --media-url https://akkoma.example.com/media --instance-name interop \
		--admin-email admin@akkoma.example.com --notify-email admin@akkoma.example.com \
		--dbhost postgres --dbname akkoma --dbuser interop --dbpass interop --rum N --indexable N --db-configurable N \
		--uploads-dir /var/lib/akkoma/uploads --static-dir /var/lib/akkoma/static \
		--listen-ip 0.0.0.0 --listen-port 4000 \
		--strip-uploads-metadata N --read-uploads-description N --anonymize-uploads N
fi
until pg_isready -q -h postgres; do sleep 1; done
PGPASSWORD=interop psql -h postgres -U interop -d akkoma \
	-c 'CREATE EXTENSION IF NOT EXISTS citext' -c 'CREATE EXTENSION IF NOT EXISTS pg_trgm' -c 'CREATE EXTENSION IF NOT EXISTS "uuid-ossp"'
/opt/akkoma/bin/pleroma_ctl migrate
exec /opt/akkoma/bin/pleroma start
