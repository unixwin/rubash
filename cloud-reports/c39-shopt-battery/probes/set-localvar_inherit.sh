shopt -s localvar_inherit
v=seed
f() { local v; echo "${v-empty}"; }
f
