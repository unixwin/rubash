shopt -s huponexit
{ ./watch & } 2>/dev/null
while [[ ! -f ready ]]; do /bin/sleep .01; done
