shopt -u localvar_inherit
v=seed
f() { local v; echo "${v-empty}"; }
f
