x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      (
        for ((i=1;i<=2;i++)); do
          :
          trap 'echo "ERR:$?:$x"' ERR
          [[ $x = a* ]] && {
            {
              printf '<%s>\n' "59:$x:$i:$j"
              (( n % 2 ))
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          } || echo "fallback:$?"
          trap - ERR
          if (( i > 1 )); then break; fi
        done
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    return 0
  }
  ! inner b
  echo "fn:$?:$x"
}
outer ab "$x"
