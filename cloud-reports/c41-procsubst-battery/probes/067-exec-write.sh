exec 6> >(tr a-z A-Z)
printf mat >&6
printf te >&6
exec 6>&-
