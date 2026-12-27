package shop;

public class OrderRepository {
    public Order find(String id) {
        return Db.queryOne("SELECT id, status, total FROM orders WHERE id = '" + id + "'");
    }

    public void save(Order o) {
        Db.update("UPDATE orders SET status = ? WHERE id = ?", o.getStatus(), o.getId());
    }
}
