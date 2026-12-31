x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    {
      i=0
      while (( i < 2 )); do
        (( ++i ))
        for j in a b; do
          :
          {
            (
              (
                case "$x" in
                  a*)
                    (( n+=1 ))
                    printf '%s\n' "2:$x:$1:$#" >&2
                    [[ $x = a* ]]
                  ;;
                  b*|*a) echo "also:$?:$x" ;&
                  *) echo "other:$x" ;;
                esac
                exit 3
              ) &
              wait -n -p who
              echo "wait:$?:${who:+set}"
            )
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          if (( i == 2 )); then continue 2; fi
        done
      done
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return 0
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
