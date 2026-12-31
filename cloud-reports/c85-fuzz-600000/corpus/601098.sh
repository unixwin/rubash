x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      (
        {
          trap 'echo "RETURN:$?:$x"' RETURN
          {
            x+=z
            printf '<%s>\n' "78:$?:$x"
            (( n % 2 ))
          } >out 2>&1
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          trap - RETURN
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit "$?"
      ) &
      wait
      echo "wait:$?"
    )
    return "$?"
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer ab "$x"
