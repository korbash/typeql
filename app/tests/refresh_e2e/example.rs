pub fn model() -> String {
    super::revisioned::model()
 .replace("UserV1:declare(\"name\", tq.String)", "")
 .replace("users.NAME = U.name","")
 .replace("identity.User)", "shop.User)")
 .replace("USER_HISTORY","USERS_HISTORY")
 .replace("DEAL_HISTORY","DEALS_HISTORY")
 .replace("local DealState", "local User = shop.User\nlocal users = User:materialized_as{database='dwh',table='USERS',refresh={mode='incremental'}}\nusers.ID = User.id.key[1]\nusers.VERSION = User.version\ndwh.USERS = users\nlocal DealState")
}

pub fn users() -> String {
    let source = model();
    let (head, end) = source.split_once("local DealState").unwrap();
    let (_, u) = end.split_once("local U = history.User").unwrap();
    format!(
        "{head}\nlocal U = history.User{}",
        u.split_once("local H = history.Deal").unwrap().0
    )
}
