x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    trap 'echo "EXIT:$?:$x"' EXIT
    v=$(
      case "$x" in
        a|b?)
          {
            if ! false; then
              (( n+=1 ))
              printf '%s\n' "31:$x:$v"
              [[ $x = a* ]]
            else
              echo "no:$x"
            fi
          } 2>&1 >out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    )
    echo "sub:$?:$v"
    return 3
  }
  inner b
  echo "fn:$?:$x"
}
outer a b
