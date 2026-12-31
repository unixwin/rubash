x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    [[ -n $x ]] && {
      (
        (
          trap 'echo "EXIT:$?:$x"' EXIT
          for ((i=1;i<=3;i++)); do
            for j in a b; do
              printf '<%s>\n' "11:$x:$1:$#"
              :
              if (( i == 2 )); then break 2; fi
              :
            done
          done
          exit "$?"
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } || echo "fallback:$?"
    return 3
  }
  inner a "$x"
  echo "fn:$?:$x"
}
outer bx
exit "$?"
