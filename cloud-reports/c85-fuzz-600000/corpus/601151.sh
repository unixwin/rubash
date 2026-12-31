x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    v=$(
      if ! false; then
        for ((i=1;i<=3;i++)); do
          echo "iter:$?:$i"
          (( n+=1 ))
          printf '<%s>\n' "5:$x:$i:$j"
          [[ $x = a* ]]
          if [[ $x = b* ]]; then continue; fi
        done
      else
        echo "no:$x"
      fi
    )
    echo "sub:$?:$v"
    trap - DEBUG
    return "$?"
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer a b
