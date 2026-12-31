f() { printf inner; :; }
trap 'printf d' DEBUG
f
echo end
