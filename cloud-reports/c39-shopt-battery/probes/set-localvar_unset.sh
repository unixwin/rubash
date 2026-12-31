shopt -s localvar_unset
v=outer
g() { unset v; }
f() { local v=inner; g; echo "${v-gone}"; }
f
