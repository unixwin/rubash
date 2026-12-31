fruit=pear
cat <(case $fruit in p*) printf stem ;& pear) printf leaf ;; esac)
