x=b
outer() {
  local x=$1
  inner() {
    local x=$1
    v=$(
      {
        (
          set -m
          (
            set -E
            trap 'echo "ERR:$?:$x"' ERR
            case "$x$1" in
              a|b?)
                (( n+=1 ))
                printf '%s\0' "67:$x:$1:$#"
                (( n % 2 ))
              ;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
            trap - ERR
            exit "$?"
          ) &
          wait -f %+
          echo "wait:$?"
        )
      } 2>out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    )
    echo "sub:$?:$v"
    return 0
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
