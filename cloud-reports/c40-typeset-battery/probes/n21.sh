# Shadow an outer variable with a local reference to the same name
note=outer
f() { local -n note=note; echo "$note"; }
f
