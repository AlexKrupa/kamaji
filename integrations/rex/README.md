# Rex integration

A pane that follows the daemon and shows each event as a macOS notification.

Run it in a Rex pane, and keep the pane open:

```sh
integrations/rex/kamaji.sh
```

It also prints each notification as a line. It uses OSC 9, which Rex shows as a notification. After
a restart of the daemon, it connects again and misses no event. Rex has no sidebar values.

Test: `bash kamaji.test.sh` in this folder.
