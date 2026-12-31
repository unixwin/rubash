exec {port}> >(cat)
printf 'oak!' >&"$port"
exec {port}>&-
