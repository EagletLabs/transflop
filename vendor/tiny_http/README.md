# tiny_http 0.12.0, changed

The library as it is on crates.io (https://github.com/tiny-http/tiny-http, MIT or Apache 2.0), without its tests and examples.
What Transflop changed is marked with "Transflop" in the source:

- `util/task_pool.rs`: in a burst of connections, one could be left waiting until another closed.
- `util/equal_reader.rs`: a request with a huge `Content-Length` made the server ask for that much memory, and stop.
- `client.rs`: the head of a request is 64 kB at most.
- `lib.rs`: requests on one connection are taken one at a time; a failure to accept a connection doesn't stop the server; a client
  that keeps still for 90 seconds is dropped.
