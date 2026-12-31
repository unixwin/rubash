# Promote a global binding to exported under a local shadow
token=global
f() { local token=local; declare -gx token=new; echo "$token"; }
f
/usr/bin/printenv token
