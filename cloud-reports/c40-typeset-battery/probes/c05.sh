# Append and enable uppercase in the same declaration
label=MiNi
declare -u label+=bar
echo "$label"
