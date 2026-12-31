x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      (
        set -o pipefail
        {
          (( n+=1 ))
          printf '<%s>\n' "17:$?:$x"
          [[ $x = a* ]]
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit "$?"
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    return 0
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
exit "$?"
