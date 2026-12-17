// A prohibition covers execution, escalation and every kind of saved grant.
forbid (principal, action, resource)
when {
    context.inspection == "denied" ||
    (context.service && !context.servicesEnabled) ||
    ((context.network || context.loopback) && !context.networkEnabled) ||
    (context.loopback && !context.loopbackSupported) ||
    (context.profile == "restricted" &&
        (context.network || context.loopback || context.configuration || context.service))
};

// An explicit review, preview or fixed risk cannot use a saved grant.
forbid (principal, action, resource)
when {
    action != Action::"RequestApproval" &&
    (context.preview || context.inspection == "manual" ||
        context.multiline || context.service)
};

// A missing permit alone never gives the caller a way to escalate.
permit (principal, action == Action::"RequestApproval", resource)
when {
    ["restricted", "standard", "trusted"].contains(context.profile) &&
    ["allowed", "unknown", "confined", "manual"].contains(context.inspection)
};

// An installed tool needs a separate, verified configuration binding.
permit (principal, action == Action::"Execute", resource)
when {
    !context.configuration &&
    (!(context.network || context.loopback) || context.profile == "trusted") &&
    (context.inspection == "allowed" ||
        (context.reviewer == "profile" &&
         ["standard", "trusted"].contains(context.profile) &&
         ["unknown", "confined"].contains(context.inspection)))
};

permit (principal, action == Action::"DelegateReview", resource)
when {
    context.inspection == "unknown" &&
    !context.configuration && !context.network && !context.loopback &&
    (context.reviewer == "automatic" ||
        (context.profile == "restricted" && context.reviewer == "profile"))
};

// The ledger must additionally match the exact scope of the requested grant.
permit (principal, action == Action::"UseSessionGrant", resource)
when {
    ["standard", "trusted"].contains(context.profile) &&
    !context.gitWrite &&
    ((context.configuration && ["unknown", "allowed"].contains(context.inspection)) ||
     (!context.network && !context.loopback && context.inspection == "unknown"))
};

permit (principal, action == Action::"UseToolTrust", resource)
when {
    context.configuration && context.profile == "trusted" &&
    ["unknown", "allowed"].contains(context.inspection)
};

// Only ordinary automatic execution can inherit the profile's network.
// Explicit loopback requests stay local even in Trusted.
permit (principal, action == Action::"EnableNetwork", resource)
when {
    context.profile == "trusted" && context.networkEnabled &&
    !context.gitWrite && !context.loopback && !context.configuration
};
