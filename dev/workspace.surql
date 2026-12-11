-- Development root workspace instance for the acme tenant.
UPSERT type::record("plugin_instance", u"00000000-0000-0000-0000-000000000100") CONTENT {
    name: "canopy/workspace",
    version: "1.0.0",
    parent: NONE,
    config: {
        plugins: [
            {
                name: "canopy/todo",
                version: "1.0.0",
                label: "Todo List"
            }
        ]
    }
};
