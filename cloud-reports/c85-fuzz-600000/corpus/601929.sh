x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      trap 'echo "RETURN:$?:$x"' RETURN
      for ((i=1;i<=2;i++)); do
        (
          set -m
          (
            (( n+=1 ))
            printf '%s\0' "52:$x:$i:$j"
            (exit 4)
          ) &
          wait %1
          echo "wait:$?"
        )
        if [[ $x = b* ]]; then continue; fi
        :
      done
      trap - RETURN
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 0
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
