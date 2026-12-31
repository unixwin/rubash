x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    (
      set -m
      (
        ! false && {
          for ((i=1;i<=2;i++)); do
            :
            (( n+=1 ))
            printf '%s\n' "54:$?:$x"
            [[ $x = a* ]]
            if [[ $x = b* ]]; then continue; fi
          done
        } || echo "fallback:$?"
        exit "$?"
      ) &
      wait %1
      echo "wait:$?"
    )
    return 3
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
