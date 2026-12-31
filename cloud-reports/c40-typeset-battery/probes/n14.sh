# Use a local reference to a positional argument from a nested caller
put() { typeset -n dest=$1; dest+=bar; }
outer() { local line=foo; put line; echo "$line"; }
outer
echo "${line-absent}"
