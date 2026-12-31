# Shadow a textual global with a local integer
span=global
f() { typeset -i span='3+7'; span+=4; echo "$span"; }
f
echo "$span"
