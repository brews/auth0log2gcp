# auth0log2gcp

[![codecov](https://codecov.io/gh/brews/auth0log2gcp/graph/badge.svg?token=9KX1UHWC4Q)](https://codecov.io/gh/brews/auth0log2gcp)
[![Cargo Build & Test](https://github.com/brews/auth0log2gcp/actions/workflows/rust.yml/badge.svg)](https://github.com/brews/auth0log2gcp/actions/workflows/rust.yml)
[![Container](https://github.com/brews/auth0log2gcp/actions/workflows/container.yml/badge.svg)](https://github.com/brews/auth0log2gcp/actions/workflows/container.yml)

A small web server to quickly stream Auth0 logs to Google Cloud (GCP) logging service.

> [!WARNING]
> This program does not have features to securely run alone in a production environment or exposed to the public internet. Be sure to take appropriate step to protect the server endpoint from unwanted traffic.

## Example

The program is designed to quickly ingest logged events from Auth0 through a custom webhook hosted on Cloud Run, Kubernetes or a VM, but you can send your own requests locally for testing and development.

First, lets generate an API key for this test

```shell
  APIKEY=$(openssl rand -base64 40)
```

Start the server. Here we're using the container directly.

```shell
  docker run --rm  -p 127.0.0.1:8000:8000 \
    -e AUTH0LOG2GCP_LOG_NAME="projects/my-gcp-project-123/logs/mylogid-123" \
    -e AUTH0LOG2GCP_APIKEY="${APIKEY}" \
    -e HOST="0.0.0.0" \
    -e PORT="8000" \
    auth0log2gcp:dev
```

Note that we're passing the name of the GCP log we'd like the program to send log entries to. The GCP project must already exist and the program must have permissions to write log entries.

```shell
  curl "http://localhost:8000/logs" \
    -H "x-apikey: ${APIKEY}" \
    -H 'Content-Type: application/json' \
    --data-raw '[{"log_id":"example-log-id-124","data":{"date":"2026-11-24T17:08:26.548Z","type":"example_event","description":"Example event description","client_id":"client-123","client_name":"Example Client","ip":"54.184.241.96","details":{"first_name":"SqTlFHcvV03gCbGp","last_name":"lMsS7Bb5cAAgLQir","email":"t9mOdxXq2SLwmooc","phone":"zOR7NuzV9yBZTDzG","address":"NEz4TJVhfTy6i91R","username":"J3i7IJgrKkI2Carf"}}},{"log_id":"example-log-id-654","data":{"date":"2026-11-25T17:03:26.548Z","type":"example_event","description":"Example event description","client_id":"client-123","client_name":"Example Client","user_id":"user-456","ip":"54.184.241.96","log_id":"log-789","details":{"first_name":"OptXEQtej8QbbDfW","last_name":"n6GR8gELuRaakMkX","email":"wZLJ4mDGNz3gupUZ","phone":"zOR7NuzV9yBZTDzG","address":"NEz4TJVhfTy6i91R","username":"c8a5BTwo2Iq2aXin"}}}]'
```

> [!NOTE]
> If you successfully POST logs entries but they do not appear in GCP logging, be sure that they are logging events that fall within your GCP log's *retention period* and do not have timestamps more than 24 hours into the future.

> [!TIP]
> Rather than setting the API key directly, a more secure option is to guard the key in Google Secret Manager. The program can access it on startup by setting the secret's name to the `AUTH0LOG2GCP_APIKEY_SECRET` environment variable.

The program also responds to `GET` requests to the `/ready` endpoint with status code 200 when ready to receive requests.

```shell
  curl -v "http://localhost:8000/ready"
```

## Installation

The program is typically run from prebuilt container images.

### Building from source

To build this from source you will need the Git Version Control System and the Rust toolchain.

First clone the repository.

Compile and run from source

```shell
# Use --locked for deterministic builds.
cargo run --locked

# Use --release for optimized builds without debugging symbols
```

### Local container build

With docker installed and configured for your system, run

```shell
  docker build -t auth0log2gcp:dev .
```

to build a container image tagged `auth0log2gcp:dev`.

## Configuration

Configurations are set through environment variables.

| Environment variable | Description |
| --- | --- |
| `AUTH0LOG2GCP_LOG_NAME` | Required. GCP log resource to write incoming log entries to. e.g., `"projects/[PROJECT_ID]/logs/[LOG_ID]"`, `"organizations/[ORGANIZATION_ID]/logs/[LOG_ID]"`, or `"folders/[FOLDER_ID]/logs/[LOG_ID]"`. Where `[LOG_ID]` is URL encoded like `"projects/my-project-id/logs/syslog"` or `"organizations/123/logs/cloudaudit.googleapis.com%2Factivity"`.
| `AUTH0LOG2GCP_APIKEY_SECRET` | Optional. GCP Secret Manager secret name from which to draw for an API key. For example, `"projects/PROJECT_ID/secrets/SECRET_ID/versions/latest"` If set, request headers under the "x-apikey" field will be checked for this key. If this and "apikey" are unset, no auth is used.
| `AUTH0LOG2GCP_APIKEY` | Optional. Key to check for in request headers under the "x-apikey" field. No auth is used if this and `AUTH0LOG2GCP_APIKEY_SECRET` are unset.
| `HOST`| Required. IPv4 or IPv6 address to listen for requests. E.g. `"127.0.0.1"` or `"::1"`. |
| `PORT`| Required. Port over which to listen for requests. E.g. `"8000"`. |
| `RUST_LOG` | Optional. Logging level, i.e., `"TRACE"`, `"DEBUG"`, `"INFO"`, `"WARN"`, `"ERROR"`. Default is `"INFO"`. |
| `AUTH0LOG2GCP_DRYRUN` | Optional. Submit requests to log storage service backend in "dry run" mode. Requests will be submitted to the service but log entries will not be stored or persist. |

You can see additional options from the CLI. More information is available from `--help`, for example

```shell
docker run --rm auth0log2gcp:dev --help
```

or from source

```shell
cargo run -- --help
```


## Support

auth0log2gcp releases use semantic versioning. Best effort is made to note breaking changes to the application and its web API as documented. This does not include breaking changes to the application's Rust API.

auth0log2gcp is open-source software made available under the terms of either the MIT License or the Apache License 2.0, at your option. The included log schemas made available by auth0, in auth0-log-schemas/, are available under the Apache License 2.0.
