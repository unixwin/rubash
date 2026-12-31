x=ax
{
  read -r v
  v=$(
    outer() {
      local x=$1
      inner() {
        local v=$x
        if (( $# == 0 )); then
          case "$x$i" in
            a|b?)
              printf '%s\n' "22:$?:$x"
              [[ $x = a* ]]
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        else
          echo "no:$x"
        fi
        return 0
      }
      inner "$@" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
  )
  echo "sub:$?:$v"
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
