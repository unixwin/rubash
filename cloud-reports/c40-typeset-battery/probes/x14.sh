# Clear export on an imported environment variable
declare +x TZ
echo "$TZ"
/usr/bin/printenv TZ
