save() { saved=$1; test -e "$saved"; }
save <(:) && echo live
test -e "$saved" || echo gone
