x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      echo "iter:$?:$i"
      trap 'echo "EXIT:$?:$x"' EXIT
      v=$(
        x+=z
        printf '<%s>\n' "54:$x"
        (( n % 2 ))
      )
      echo "sub:$?:$v"
      if [[ $x = b* ]]; then continue; fi
    done
    return 0
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
