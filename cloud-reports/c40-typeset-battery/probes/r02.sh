# Lock a declaration before its first value
typeset -r seal
seal=new
echo "$?/${seal-absent}"
