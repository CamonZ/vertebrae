/// The account's locations, projects and memberships in one snapshot.
///
/// Fails on a Sacrum without project locations or checkout inventories.
pub const LIST_PROJECT_LOCATIONS: &str = r#"
    query ListProjectLocations {
        daemons {
            id
            display_name
            status
            location_id
            connection_status
            last_seen_at
        }
        projects {
            id
            name
            slug
            require_locations
            require_capabilities
            locations {
                location_id
                enabled
                ready
                revision
                reported_at
            }
            availability {
                ...CheckoutFields
            }
        }
    }
"#;

/// Setting what is already set changes nothing.
pub const SET_PROJECT_LOCATION: &str = r#"
    mutation SetProjectLocation($projectId: Uuid4!, $locationId: Uuid4!, $enabled: Boolean!) {
        setProjectLocation(projectId: $projectId, locationId: $locationId, enabled: $enabled) {
            enabled
        }
    }
"#;

/// What Sacrum knows about each project's checkouts, and whether it insists on
/// them before it sends work.
pub const PROJECT_AVAILABILITY: &str = r#"
    query ProjectAvailability {
        daemons {
            id
            display_name
            status
            location_id
            connection_status
            last_seen_at
        }
        projects {
            id
            name
            slug
            origin
            require_locations
            require_capabilities
            availability {
                ...CheckoutFields
            }
        }
    }
"#;

pub const CHECKOUT_FIELDS: &str = r#"
    fragment CheckoutFields on ProjectAvailability {
        location_id
        discovery
        policy
        readiness
        available
        discovered_at
    }
"#;
