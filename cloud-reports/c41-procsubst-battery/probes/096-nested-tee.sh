cat <(printf frost | tee >(tr a-z A-Z) >/dev/null)
