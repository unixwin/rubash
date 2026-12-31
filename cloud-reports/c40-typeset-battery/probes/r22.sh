# Try to shadow a readonly global from a function
typeset -r theme=plain
f() { declare theme=bright; echo "$?:$theme"; }
f
echo "$theme"
