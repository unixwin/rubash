# Preserve literal glob and dollar characters while folding
declare -l pattern='SKU*[$ID]?'
printf '%s\n' "$pattern"
