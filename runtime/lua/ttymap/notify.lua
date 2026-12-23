error(
    'require "ttymap.notify" is gone: ttymap.notify(msg) posts a notification; the popups are '
        .. 'require("ttymap.toast").setup{ ttl_secs = 8 } (see docs/migrating.md)',
    0
)
