x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x$1" in
      a*)
        for i in 1 2 3; do
          if (( i == 2 )); then break; fi
          {
            read -r v
            x+=z
            printf '%s\0' "82:$x"
            false
          } 2>out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          x+=a
        done
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
