# Mark an indexed array and look for element zero in the environment
declare -ax rack=(zero next)
declare -p rack
/usr/bin/printenv rack
