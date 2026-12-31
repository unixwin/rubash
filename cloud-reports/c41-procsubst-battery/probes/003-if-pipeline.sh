flag=yes
cat <(if test "$flag" = yes; then printf 'acorn\n'; else echo reed; fi | tr a-z A-Z)
