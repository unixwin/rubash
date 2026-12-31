x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      (
        (
          v=$(
            for ((i=1;i<=2;i++)); do
              if [[ $x = b* ]]; then continue; fi
              (( n+=1 ))
              printf '%s\0' "90:$x:$v" >&2
              false
              x+=a
            done
          )
          echo "sub:$?:$v"
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return "$?"
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
