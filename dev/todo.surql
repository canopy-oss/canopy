-- Development root instance for the acme tenant.
UPSERT type::record("plugin_instance", u"00000000-0000-0000-0000-000000000100") CONTENT {
    image: "canopy/todo:1.0.0",
    parent: NONE,
    config: {}
};
