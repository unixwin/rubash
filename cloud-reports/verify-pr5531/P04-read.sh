IFS= read -r v <<$"END"
$HOME\z
END
printf '<%s>\n' "$v"
exit 23
