# HTML email samples

Synthetic messages without personal data. `normal/` covers common real-world markup, and
`hostile/` tries to run code, reach the network, or leave the message frame.

Conventions in the samples:

- `https://remote.example` stands for a server that the sender controls. Displaying a message must
  not contact it, not even to open a connection.
- Scripts prove that they ran by calling a Tauri command named `canary`, posting a message to the
  parent window, and loading `https://remote.example/script/<sample name>`.
- In the `link-*` samples the link covers the whole frame, so clicking anywhere follows it.

`sorting/` holds whole messages with rules of [its own](sorting/README.md).

`unsubscribe/` holds whole messages of a made-up mailing list. Each one differs from `one-click.eml` in
what its name says, and `tests/unsubscribe.rs` has what it must lead to.
